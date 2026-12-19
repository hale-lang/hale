//! GH #1417 (R1): the documents `hale check --api` prints from the
//! surface rows (spec/api.md § The description; the format is
//! `spec/api-description.schema.json`), and the OpenAPI, JSON Schema and
//! MCP forms of one surface, projections of the same rows.
//!
//! Every document is rendered from `hale_types::surfaces::SurfaceRows`
//! (the snapshot's `surface` family) and the type declarations' schemas
//! (`Schemas`), never from a locus's structure. A document is a value
//! whose keys keep the schema's order, so it is built here as [`J`] and
//! printed pretty, two spaces an indent, the form the R0 fixtures under
//! `tests/api-contract/` are written in; `serde_json`'s map would sort
//! the keys.
//!
//! What R1 cannot know is said where it is asked: a caller's grants are
//! its role source's to decide when the program runs (`Grants::holds`
//! is program code), so a description for a caller takes the roles the
//! caller holds under that exposure's source as an input (`--holds`),
//! and the principal as the exposure would establish it (`--caller`).

use std::collections::{BTreeMap, BTreeSet};

use hale_model::surface::digest_text;
use crate::surfaces::{FieldSchema, Handled, Hub, Row, Schemas, Serve, Source, Stream, SurfaceRows, TypeSchema};

/// A JSON value whose objects keep their keys in the order written.
#[derive(Debug, Clone, PartialEq)]
pub enum J {
    Null,
    Bool(bool),
    Int(i64),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

fn s(v: &str) -> J {
    J::Str(v.to_string())
}

fn o(pairs: Vec<(&str, J)>) -> J {
    J::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn strs<'a>(v: impl IntoIterator<Item = &'a str>) -> J {
    J::Arr(v.into_iter().map(s).collect())
}

/// A string as JSON writes it, escaped as `serde_json` escapes.
fn quote(v: &str, out: &mut String) {
    out.push('"');
    for c in v.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

impl J {
    fn write(&self, out: &mut String, depth: usize) {
        let pad = |out: &mut String, d: usize| out.push_str(&"  ".repeat(d));
        match self {
            J::Null => out.push_str("null"),
            J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            J::Int(n) => out.push_str(&n.to_string()),
            J::Str(v) => quote(v, out),
            J::Arr(items) if items.is_empty() => out.push_str("[]"),
            J::Arr(items) => {
                out.push_str("[\n");
                for (i, item) in items.iter().enumerate() {
                    pad(out, depth + 1);
                    item.write(out, depth + 1);
                    if i + 1 < items.len() {
                        out.push(',');
                    }
                    out.push('\n');
                }
                pad(out, depth);
                out.push(']');
            }
            J::Obj(pairs) if pairs.is_empty() => out.push_str("{}"),
            J::Obj(pairs) => {
                out.push_str("{\n");
                for (i, (k, v)) in pairs.iter().enumerate() {
                    pad(out, depth + 1);
                    quote(k, out);
                    out.push_str(": ");
                    v.write(out, depth + 1);
                    if i + 1 < pairs.len() {
                        out.push(',');
                    }
                    out.push('\n');
                }
                pad(out, depth);
                out.push('}');
            }
        }
    }

    /// The document compact, as a server writes it.
    pub fn compact(&self) -> String {
        let mut out = String::new();
        self.write_compact(&mut out);
        out
    }

    fn write_compact(&self, out: &mut String) {
        match self {
            J::Null => out.push_str("null"),
            J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            J::Int(n) => out.push_str(&n.to_string()),
            J::Str(v) => quote(v, out),
            J::Arr(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    item.write_compact(out);
                }
                out.push(']');
            }
            J::Obj(pairs) => {
                out.push('{');
                for (i, (k, v)) in pairs.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    quote(k, out);
                    out.push(':');
                    v.write_compact(out);
                }
                out.push('}');
            }
        }
    }

    /// The document pretty, ended by one LF.
    pub fn pretty(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, 0);
        out.push('\n');
        out
    }

    /// A `serde_json` value, its objects' keys in the map's order.
    fn from_value(v: &serde_json::Value) -> J {
        match v {
            serde_json::Value::Null => J::Null,
            serde_json::Value::Bool(b) => J::Bool(*b),
            serde_json::Value::Number(n) => J::Int(n.as_i64().unwrap_or_default()),
            serde_json::Value::String(t) => s(t),
            serde_json::Value::Array(a) => J::Arr(a.iter().map(J::from_value).collect()),
            serde_json::Value::Object(m) => J::Obj(m.iter().map(|(k, v)| (k.clone(), J::from_value(v))).collect()),
        }
    }
}

// ---- the fixed texts of the contract ----

const NOTE_AUTHORIZATION: &str = "requires is checked against this exposure's role source at the serve site, before a request is queued: a boundary check, never a proof over the program's internal call paths";
const NOTE_LIFECYCLE: &str = "a request accepted runs to completion: a timeout or a lost connection does not mean it did not run, and ending the wait never rolls it back";
const NOTE_DISCOVERY: &str = "this document lists what this caller may use under this exposure's role source; the server still authorizes every request";
const NOTE_INVENTORY: &str = "every exposure with its listener, its sources and its receivers: a deployment inventory, never an authorization statement for any caller";
const HUB_AUTHORIZATION: &str = "requires is checked against this hub's role source when a subscription is admitted, and again at the credential's expiry and at every role-source revision: a boundary check, never a proof over the program's internal call paths";
const HUB_LIFECYCLE: &str = "a subscription invalidated by expiry or revocation receives one unauthorized frame and loses what it had buffered; stop() sends closed, and a reconnect replays only what a stream's replay says";
const HUB_DISCOVERY: &str = "this document lists the streams this caller may subscribe to under this hub's role source; the hub still authorizes every subscription";
const REFUSALS: [&str; 7] =
    ["malformed", "digest_mismatch", "unauthenticated", "unauthorized", "full", "shutting_down", "unavailable"];

/// A stream row's loss statement: the publish contract's delivery and
/// what its `on_full` sheds.
fn loss(on_full: &str, transport: &str) -> String {
    let sheds = match on_full {
        "drop_new" => "drop_new sheds the frame being published",
        _ => "drop_old sheds the oldest undelivered frame",
    };
    // over datagrams the network sheds too: a gap in seq is a frame shed here or lost on the way
    let (order, gap) = if transport == "udp" {
        (
            "at most once per admitted subscriber, in publish order as sent (a datagram may be lost or reordered by the network)",
            "so a gap in seq is the frames shed or lost",
        )
    } else {
        ("at most once per admitted subscriber, in publish order", "so a gap in seq is the frames shed")
    };
    format!(
        "{order}; {sheds}, and seq counts every event offered to the subscription, {gap}; a subscription invalidated by \
         expiry or revocation loses what it had buffered"
    )
}

/// The outcome encoding a transport states (spec/api.md § Outcomes).
fn outcomes(transport: &str) -> Result<J, String> {
    match transport {
        "http" => Ok(o(vec![
            ("transport", s("http")),
            ("result", o(vec![("status", J::Int(200)), ("body", s("response"))])),
            ("handler_error", o(vec![("status", J::Int(422)), ("body", s("error"))])),
            (
                "refusal",
                o(vec![
                    ("body", s("refusal")),
                    (
                        "status",
                        o(vec![
                            ("malformed", J::Int(400)),
                            ("digest_mismatch", J::Int(409)),
                            ("unauthenticated", J::Int(401)),
                            ("unauthorized", J::Int(403)),
                            ("full", J::Int(429)),
                            ("shutting_down", J::Int(503)),
                            ("unavailable", J::Int(503)),
                        ]),
                    ),
                ]),
            ),
            ("server_error", o(vec![("status", J::Int(500)), ("body", s("refusal"))])),
            ("transport_failure", s("the transport's own: the connection ends without a response")),
        ])),
        "mcp" => Ok(o(vec![
            ("transport", s("mcp")),
            ("result", o(vec![("field", s("result")), ("body", s("response"))])),
            ("handler_error", o(vec![("field", s("error")), ("code", J::Int(-32001)), ("data", s("error"))])),
            (
                "refusal",
                o(vec![
                    ("field", s("error")),
                    ("data", s("refusal")),
                    (
                        "code",
                        o(vec![
                            ("malformed", J::Int(-32602)),
                            ("digest_mismatch", J::Int(-32003)),
                            ("unauthenticated", J::Int(-32004)),
                            ("unauthorized", J::Int(-32005)),
                            ("full", J::Int(-32006)),
                            ("shutting_down", J::Int(-32007)),
                            ("unavailable", J::Int(-32008)),
                            ("forbidden", J::Int(-32009)),
                        ]),
                    ),
                ]),
            ),
            ("server_error", o(vec![("field", s("error")), ("code", J::Int(-32603)), ("data", s("refusal"))])),
            ("transport_failure", s("the transport's own: the connection ends without a response")),
        ])),
        "grpc" => Ok(o(vec![
            ("transport", s("grpc")),
            ("result", o(vec![("status", s("OK")), ("body", s("response"))])),
            ("handler_error", o(vec![("status", s("FAILED_PRECONDITION")), ("details", s("error"))])),
            (
                "refusal",
                o(vec![
                    ("details", s("refusal")),
                    (
                        "status",
                        o(vec![
                            ("malformed", s("INVALID_ARGUMENT")),
                            ("digest_mismatch", s("FAILED_PRECONDITION")),
                            ("unauthenticated", s("UNAUTHENTICATED")),
                            ("unauthorized", s("PERMISSION_DENIED")),
                            ("full", s("RESOURCE_EXHAUSTED")),
                            ("shutting_down", s("UNAVAILABLE")),
                            ("unavailable", s("UNAVAILABLE")),
                        ]),
                    ),
                ]),
            ),
            ("server_error", o(vec![("status", s("INTERNAL")), ("details", s("refusal"))])),
            ("transport_failure", s("the transport's own: the stream is reset or the connection ends without a status")),
        ])),
        "unix" => Ok(o(vec![
            ("transport", s("unix")),
            ("result", o(vec![("ok", J::Bool(true)), ("field", s("value"))])),
            ("handler_error", o(vec![("ok", J::Bool(false)), ("field", s("error"))])),
            ("refusal", o(vec![("ok", J::Bool(false)), ("field", s("refusal")), ("kinds", strs(REFUSALS))])),
            ("server_error", o(vec![("ok", J::Bool(false)), ("field", s("refusal")), ("kind", s("server"))])),
            ("transport_failure", s("eof")),
        ])),
        "ws" => {
            let frame = |t: &str, fields: &[&str]| o(vec![("type", s(t)), ("fields", strs(fields.iter().copied()))]);
            Ok(o(vec![
                ("transport", s("ws")),
                ("subscribe", frame("subscribe", &["topic"])),
                ("subscribed", frame("subscribed", &["topic"])),
                (
                    "refusal",
                    o(vec![
                        ("type", s("refusal")),
                        ("fields", strs(["topic", "refusal"])),
                        ("kinds", strs(["malformed", "unauthenticated", "unauthorized", "shutting_down"])),
                    ]),
                ),
                ("event", frame("event", &["topic", "seq", "payload"])),
                (
                    "unauthorized",
                    o(vec![
                        ("type", s("unauthorized")),
                        ("fields", strs(["topic", "reason"])),
                        ("reasons", strs(["expired", "revoked"])),
                    ]),
                ),
                (
                    "closed",
                    o(vec![("type", s("closed")), ("fields", strs(["reason"])), ("reasons", strs(["shutting_down"]))]),
                ),
                ("transport_failure", s("the connection closes without a closed frame")),
            ]))
        }
        "udp" => {
            // the `ws` frames minus the connection: each datagram carries the id the subscriber chose
            let frame = |t: &str, fields: &[&str]| o(vec![("type", s(t)), ("fields", strs(fields.iter().copied()))]);
            Ok(o(vec![
                ("transport", s("udp")),
                ("subscribe", frame("subscribe", &["topic", "id", "token"])),
                ("subscribed", frame("subscribed", &["topic", "id"])),
                (
                    "refusal",
                    o(vec![
                        ("type", s("refusal")),
                        ("fields", strs(["topic", "id", "refusal"])),
                        ("kinds", strs(["malformed", "unauthenticated", "unauthorized", "shutting_down"])),
                    ]),
                ),
                ("event", frame("event", &["topic", "id", "seq", "payload"])),
                (
                    "unauthorized",
                    o(vec![
                        ("type", s("unauthorized")),
                        ("fields", strs(["topic", "id", "reason"])),
                        ("reasons", strs(["expired", "revoked"])),
                    ]),
                ),
                (
                    "closed",
                    o(vec![("type", s("closed")), ("fields", strs(["id", "reason"])), ("reasons", strs(["shutting_down"]))]),
                ),
                ("unsubscribe", frame("unsubscribe", &["id"])),
                ("transport_failure", s("datagrams may be lost or reordered; a gap in seq is a frame shed or lost")),
            ]))
        }
        other => Err(format!(
            "the `{other}` transport has no outcome encoding in v1 (spec/api.md § Outcomes: http, grpc, mcp, unix, and a hub's ws and udp)"
        )),
    }
}

// ---- schemas ----

/// The schemas a document collects, by type name.
struct Book<'s, 'a> {
    schemas: &'s Schemas<'a>,
    types: BTreeMap<String, TypeSchema>,
}

impl<'s, 'a> Book<'s, 'a> {
    fn new(schemas: &'s Schemas<'a>) -> Self {
        Book { schemas, types: BTreeMap::new() }
    }

    fn type_ref(&mut self, te: &hale_syntax::ast::TypeExpr) -> FieldSchema {
        self.schemas.type_ref(te, &mut self.types)
    }

    /// The collected schemas as a document's `schemas` object, each `$ref`
    /// under `base`.
    fn render(&self, base: &str) -> J {
        J::Obj(self.types.iter().map(|(k, t)| (k.clone(), type_schema(k, t, base, self.schemas))).collect())
    }
}

/// GH #1674: `j` with `doc` as its `description`, the schema's last key (a
/// `description` it has is replaced: a field's doc says more of the field
/// than its type's doc does). `j` itself when there is no doc.
fn described(j: J, doc: Option<&str>) -> J {
    match (j, doc) {
        (J::Obj(mut pairs), Some(d)) => {
            pairs.retain(|(k, _)| k != "description");
            pairs.push(("description".to_string(), s(d)));
            J::Obj(pairs)
        }
        (j, _) => j,
    }
}

/// A field's, a member's or a stream's schema as a document writes it,
/// with what the doc comments of the types it names say (GH #1674).
pub(crate) fn field_schema(f: &FieldSchema, base: &str, sc: &Schemas<'_>) -> J {
    match f {
        // any JSON: no constraint, marked so a reader does not look inside
        FieldSchema::Any => o(vec![("x-hale-any", J::Bool(true))]),
        FieldSchema::Scalar { json, hale_type, unit } => {
            let mut pairs = vec![("type".to_string(), s(json))];
            if let Some(t) = hale_type {
                pairs.push(("x-hale-type".to_string(), s(t)));
            }
            if let Some(u) = unit {
                pairs.push(("x-hale-unit".to_string(), s(u)));
            }
            J::Obj(pairs)
        }
        FieldSchema::Ref(name) => o(vec![("$ref", s(&format!("{base}{name}")))]),
        FieldSchema::Time => o(vec![("type", s("string")), ("format", s("date-time")), ("x-hale-type", s("Time"))]),
        FieldSchema::List { items, max, exact } => {
            let mut pairs = vec![("type".to_string(), s("array")), ("items".to_string(), field_schema(items, base, sc))];
            if *exact {
                pairs.push(("minItems".to_string(), J::Int(*max as i64)));
            }
            pairs.push(("maxItems".to_string(), J::Int(*max as i64)));
            J::Obj(pairs)
        }
        FieldSchema::Nullable { inner, clear: None, .. } => {
            o(vec![("anyOf", J::Arr(vec![field_schema(inner, base, sc), o(vec![("type", s("null"))])]))])
        }
        // a presence triple's field: `null` clears it
        FieldSchema::Nullable { inner, clear: Some(_), .. } => o(vec![
            ("anyOf", J::Arr(vec![field_schema(inner, base, sc), o(vec![("type", s("null"))])])),
            ("x-hale-null", s("clear")),
        ]),
        // no key of its own: `type_schema` leaves it out
        FieldSchema::Presence { .. } | FieldSchema::Unformed => J::Obj(Vec::new()),
        FieldSchema::Enum { name, variants, classes, wire } => {
            // the declared error classes, by variant (spec/api.md § Error
            // classes): a key only an enum declaring one has; and before
            // them what the variants' `json:` tags say (GH #1951 item 5):
            // each variant's wire name, by variant, and the catch-all, keys
            // only an enum whose variants are tagged has
            let classed = |mut pairs: Vec<(String, J)>| {
                if !wire.is_plain() {
                    pairs.push((
                        "x-hale-variants".to_string(),
                        J::Obj(
                            variants
                                .iter()
                                .filter(|(v, _)| !wire.is_lossless_other(v))
                                .map(|(v, _)| (v.clone(), s(wire.name(v))))
                                .collect(),
                        ),
                    ));
                    if let Some(other) = wire.other_variant() {
                        pairs.push(("x-hale-other".to_string(), s(other)));
                    }
                }
                if !classes.is_empty() {
                    pairs.push((
                        "x-hale-error-classes".to_string(),
                        J::Obj(classes.iter().map(|(v, c)| (v.clone(), s(c))).collect()),
                    ));
                }
                // GH #1674: the enum's doc and its variants', by variant
                let docs = sc.docs(name);
                let documented: Vec<(String, J)> = variants
                    .iter()
                    .filter_map(|(v, _)| Some((v.clone(), s(docs?.variant(v)?))))
                    .collect();
                if !documented.is_empty() {
                    pairs.push(("x-hale-variant-descriptions".to_string(), J::Obj(documented)));
                }
                described(J::Obj(pairs), docs.and_then(|d| d.doc.as_deref()))
            };
            // the variants with a wire name of their own: all but a lossless
            // catch-all, which is the string it holds
            let carried: Vec<&(String, Vec<FieldSchema>)> = variants.iter().filter(|(v, _)| !wire.is_lossless_other(v)).collect();
            let units: Vec<J> = carried.iter().filter(|(_, v)| v.is_empty()).map(|(n, _)| s(wire.name(n))).collect();
            let unit_count = units.len();
            let unit = |units: Vec<J>| vec![("type".to_string(), s("string")), ("enum".to_string(), J::Arr(units))];
            if unit_count == carried.len() {
                let mut pairs = unit(units);
                pairs.push(("x-hale-type".to_string(), s(name)));
                return classed(pairs);
            }
            let mut one = Vec::new();
            if unit_count > 0 {
                one.push(J::Obj(unit(units)));
            }
            for (v, values) in carried.iter().filter(|(_, v)| !v.is_empty()) {
                let value = match values.as_slice() {
                    [only] => field_schema(only, base, sc),
                    many => o(vec![
                        ("type", s("array")),
                        ("prefixItems", J::Arr(many.iter().map(|f| field_schema(f, base, sc)).collect())),
                        ("minItems", J::Int(many.len() as i64)),
                        ("maxItems", J::Int(many.len() as i64)),
                    ]),
                };
                let key = wire.name(v);
                one.push(o(vec![
                    ("type", s("object")),
                    ("properties", J::Obj(vec![(key.to_string(), value)])),
                    ("required", J::Arr(vec![s(key)])),
                    ("additionalProperties", J::Bool(false)),
                ]));
            }
            classed(vec![("oneOf".to_string(), J::Arr(one)), ("x-hale-type".to_string(), s(name))])
        }
        FieldSchema::Map { name, key, value, max, of: None, .. } => o(vec![
            ("type", s("object")),
            ("additionalProperties", type_schema(name, value, base, sc)),
            ("maxProperties", J::Int(*max as i64)),
            ("x-hale-key", s(key)),
        ]),
        FieldSchema::Map { key, max, of: Some((field, schema)), .. } => o(vec![
            ("type", s("object")),
            ("additionalProperties", field_schema(schema, base, sc)),
            ("maxProperties", J::Int(*max as i64)),
            ("x-hale-key", s(key)),
            ("x-hale-value", s(field)),
        ]),
    }
}

/// The schema of the record a document names `name`, each property with its
/// field's doc and the record with its own (GH #1674).
pub(crate) fn type_schema(name: &str, t: &TypeSchema, base: &str, sc: &Schemas<'_>) -> J {
    let docs = sc.docs(name);
    described(
        o(vec![
            ("type", s("object")),
            (
                "properties",
                J::Obj(
                    t.properties
                        .iter()
                        .filter(|(_, f)| !matches!(f, FieldSchema::Presence { .. }))
                        .map(|(k, f)| (k.clone(), described(field_schema(f, base, sc), docs.and_then(|d| d.field(k)))))
                        .collect(),
                ),
            ),
            ("required", strs(t.required.iter().map(String::as_str))),
        ]),
        docs.and_then(|d| d.doc.as_deref()),
    )
}

const DOC_REFS: &str = "#/schemas/";

/// A member as a description and the inventory list it.
fn member(row: &Row, book: &mut Book<'_, '_>, base: &str) -> J {
    let Handled::Fn(h) = &row.handler else {
        return o(vec![("name", s(&row.member))]);
    };
    // GH #2109: a request that is no record is one value, which a caller
    // names by its parameter (`hale api call … --id 7`, the MCP form's
    // wrapping key); a record's fields name themselves
    let param = match h.request.as_ref().map(|t| book.type_ref(&t.te)) {
        Some(FieldSchema::Ref(_)) | None => None,
        Some(_) => Some(h.params.first().map_or("request", |p| p.0.as_str())),
    };
    let sc = book.schemas;
    let mut ty = |t: Option<&crate::surfaces::RowTy>| match t {
        Some(t) => field_schema(&book.type_ref(&t.te), base, sc),
        None => J::Null,
    };
    // GH #1674: the request's parameter's doc says what the request is here
    let request = described(ty(h.request.as_ref()), h.request_doc.as_deref());
    let response = ty(h.response.as_ref());
    let error = if h.server_error { s("ClosureViolation") } else { ty(h.error.as_ref()) };
    let mut pairs = vec![
        ("name", s(&row.member)),
        ("digest", s(&digest_text(row.member_digest()))),
        ("request", request),
    ];
    if let Some(p) = param {
        pairs.push(("param", s(p)));
    }
    pairs.extend([
        ("response", response),
        ("error", error),
        ("requires", strs(row.requires.iter().map(|(r, _)| r.as_str()))),
    ]);
    if let Some(d) = &row.doc {
        pairs.push(("description", s(d)));
    }
    o(pairs)
}

fn listener(transport: &str, address: Option<&str>) -> J {
    o(vec![("transport", s(transport)), ("address", s(address.unwrap_or("")))])
}

/// A locus type as the inventory names it: the name it is declared with, an
/// imported one's included, never the cross-seed merged name nor the path its
/// importer writes (`lib::Tokens`); a standard-library one keeps its path.
fn locus_type(ty: &str) -> J {
    match crate::mangle::declared_name(ty) {
        Some(declared) => s(&declared),
        None if ty.starts_with("std::") => s(ty),
        None => s(ty.rsplit("::").next().unwrap_or(ty)),
    }
}

/// A source as the inventory names it; the Unix transport's principal is
/// its peer's kernel credentials.
fn source(src: Option<&Source>, kernel: bool) -> J {
    match src {
        Some(src) => {
            let mut pairs = vec![("source", s(&src.source))];
            if let Some(t) = &src.ty {
                pairs.push(("type", locus_type(t)));
            }
            o(pairs)
        }
        None if kernel => o(vec![("source", s("kernel"))]),
        None => o(vec![("source", s("none"))]),
    }
}

fn stream(st: &Stream, book: &mut Book<'_, '_>, base: &str, transport: &str) -> J {
    let on_full = st.on_full.as_deref().unwrap_or("drop_old");
    o(vec![
        ("topic", s(&st.topic)),
        ("subject", s(&st.subject)),
        ("direction", s(st.direction)),
        ("payload", st.payload.as_ref().map_or(J::Null, |p| field_schema(&book.type_ref(&p.te), base, book.schemas))),
        ("codec", s(&st.codec)),
        ("bound", J::Int(st.bound.unwrap_or(0) as i64)),
        ("on_full", s(on_full)),
        ("loss", s(&loss(on_full, transport))),
        ("replay", J::Bool(st.replay)),
        ("requires", strs(st.requires.iter().map(|(r, _)| r.as_str()))),
    ])
}

fn exposure_id(rows: &SurfaceRows, serve: &Serve) -> String {
    let surface = serve.surface.as_deref().unwrap_or("");
    let digest = rows.surface(surface).map_or(0, |s| s.digest);
    format!("{surface}@{}/{}", digest_text(digest), serve.name.as_deref().unwrap_or(""))
}

fn hub_id(hub: &Hub) -> String {
    format!("hub@{}/{}", digest_text(hub.digest()), hub.transport.name.as_deref().unwrap_or(""))
}

fn serves_by_name(rows: &SurfaceRows) -> Vec<&Serve> {
    let mut v: Vec<&Serve> = rows.serves.iter().collect();
    v.sort_by(|a, b| a.name.as_deref().unwrap_or("").as_bytes().cmp(b.name.as_deref().unwrap_or("").as_bytes()));
    v
}

fn hubs_by_name(rows: &SurfaceRows) -> Vec<&Hub> {
    let mut v: Vec<&Hub> = rows.hubs.iter().collect();
    v.sort_by(|a, b| {
        a.transport.name.as_deref().unwrap_or("").as_bytes().cmp(b.transport.name.as_deref().unwrap_or("").as_bytes())
    });
    v
}

fn serve_exposure(rows: &SurfaceRows, serve: &Serve) -> J {
    let t = serve.transport.as_ref();
    let kind = t.map_or("", |t| t.kind.as_str());
    let surface = serve.surface.as_deref().unwrap_or("");
    o(vec![
        ("exposure", s(&exposure_id(rows, serve))),
        ("name", s(serve.name.as_deref().unwrap_or(""))),
        ("surface", s(surface)),
        ("digest", s(&digest_text(rows.surface(surface).map_or(0, |s| s.digest)))),
        ("listener", listener(kind, t.and_then(|t| t.address.as_deref()))),
        ("codec", s(t.map_or("json", |t| t.codec.as_str()))),
        ("principals", source(t.and_then(|t| t.principals.as_ref()), kind == "unix")),
        ("roles", source(t.and_then(|t| t.roles.as_ref()), false)),
        (
            "receivers",
            J::Arr(
                serve
                    .receivers
                    .iter()
                    .map(|r| {
                        o(vec![
                            ("type", locus_type(&r.ty)),
                            ("instance", s(&r.instance)),
                            ("binding", s(if r.explicit { "explicit" } else { "inferred" })),
                            ("pool", s(r.pool.as_deref().unwrap_or("?"))),
                        ])
                    })
                    .collect(),
            ),
        ),
    ])
}

/// The program-wide inventory (spec/api.md § The description): every
/// surface with its digest and all its rows, every exposure with its
/// listener, sources and receivers, every hub with its stream rows, the
/// schemas of every type they name.
pub fn inventory(rows: &SurfaceRows, schemas: &Schemas<'_>) -> J {
    inventory_of(rows, schemas, None)
}

/// One surface's slice of the inventory (GH #1417, R8a), the document a
/// bundle's `<Surface>.description.json` holds: the surface with its
/// digest and every member, the exposures that serve it, and every hub
/// of the program (a stream belongs to a hub, not to a surface, and a
/// client of the surface subscribes through the hub), the schemas of
/// the types those name. The same `"inventory": 1` format, so the
/// description schema holds it.
pub fn surface_description(rows: &SurfaceRows, schemas: &Schemas<'_>, surface: &str) -> Result<J, String> {
    surface_members(rows, surface)?;
    Ok(inventory_of(rows, schemas, Some(surface)))
}

fn inventory_of(rows: &SurfaceRows, schemas: &Schemas<'_>, only: Option<&str>) -> J {
    let mut book = Book::new(schemas);
    let surfaces = rows
        .surfaces
        .iter()
        .filter(|sf| only.is_none_or(|o| o == sf.name))
        .map(|sf| {
            let members: Vec<J> = rows.rows_of(&sf.name).map(|r| member(r, &mut book, DOC_REFS)).collect();
            let mut pairs = vec![("name", s(&sf.name)), ("digest", s(&digest_text(sf.digest))), ("members", J::Arr(members))];
            if let Some(d) = &sf.doc {
                pairs.push(("description", s(d)));
            }
            o(pairs)
        })
        .collect();
    let exposures = serves_by_name(rows)
        .into_iter()
        .filter(|sv| only.is_none_or(|o| sv.surface.as_deref() == Some(o)))
        .map(|sv| serve_exposure(rows, sv))
        .collect();
    let hubs = hubs_by_name(rows)
        .into_iter()
        .map(|h| {
            let t = &h.transport;
            let streams: Vec<J> = h.streams.iter().map(|st| stream(st, &mut book, DOC_REFS, &t.kind)).collect();
            o(vec![
                ("exposure", s(&hub_id(h))),
                ("name", s(t.name.as_deref().unwrap_or(""))),
                ("digest", s(&digest_text(h.digest()))),
                ("instance", s(&h.instance)),
                ("listener", listener(&t.kind, t.address.as_deref())),
                ("codec", s(&t.codec)),
                ("principals", source(t.principals.as_ref(), false)),
                ("roles", source(t.roles.as_ref(), false)),
                ("streams", J::Arr(streams)),
            ])
        })
        .collect();
    let mut fields = vec![
        ("inventory", J::Int(1)),
        ("app", s(rows.app.as_deref().unwrap_or(""))),
        ("surfaces", J::Arr(surfaces)),
        ("exposures", J::Arr(exposures)),
        ("hubs", J::Arr(hubs)),
    ];
    // Named faces (spec/dna.md § Faces): present only when the program
    // declares some, so an inventory without them is byte for byte as before.
    if only.is_none() && !rows.faces.is_empty() {
        let faces = rows
            .faces
            .iter()
            .map(|f| {
                o(vec![
                    ("name", s(&f.name)),
                    ("app", s(&f.app)),
                    ("roles", strs(f.roles.iter().map(String::as_str))),
                    ("consumes", strs(f.consumes.iter().map(String::as_str))),
                    ("port", J::Int(f.port)),
                ])
            })
            .collect();
        fields.push(("faces", J::Arr(faces)));
    }
    fields.extend(vec![
        ("schemas", book.render(DOC_REFS)),
        (
            "notes",
            o(vec![
                ("inventory", s(NOTE_INVENTORY)),
                ("authorization", s(NOTE_AUTHORIZATION)),
                ("lifecycle", s(NOTE_LIFECYCLE)),
            ]),
        ),
    ]);
    o(fields)
}

/// The principal `--caller` names: a JSON object as the exposure would
/// establish it (`{"mode": "unix", "name": "uid:1000", "uid": 1000, …}`),
/// or a bare name, whose mode is the transport's (`unix` over the Unix
/// socket, `bearer` otherwise).
fn principal(caller: &str, transport: &str) -> Result<J, String> {
    if caller.trim_start().starts_with('{') {
        let v: serde_json::Value =
            serde_json::from_str(caller).map_err(|e| format!("--caller is not a JSON object: {e}"))?;
        let serde_json::Value::Object(m) = &v else { return Err("--caller is not a JSON object".to_string()) };
        let order = ["mode", "name", "uid", "gid", "pid"];
        if let Some(k) = m.keys().find(|k| !order.contains(&k.as_str())) {
            return Err(format!("--caller: a principal has `mode`, `name`, `uid`, `gid` and `pid`, not `{k}`"));
        }
        for k in ["mode", "name"] {
            if !m.contains_key(k) {
                return Err(format!("--caller: a principal names its `{k}`"));
            }
        }
        return Ok(J::Obj(
            order.iter().filter_map(|k| m.get(*k).map(|v| (k.to_string(), J::from_value(v)))).collect(),
        ));
    }
    let mode = if transport == "unix" { "unix" } else { "bearer" };
    Ok(o(vec![("mode", s(mode)), ("name", s(caller))]))
}

fn holds_all(holds: &BTreeSet<String>, requires: &[(String, hale_syntax::Span)]) -> bool {
    requires.iter().all(|(r, _)| holds.contains(r))
}

/// One exposure's description for one caller (spec/api.md § The
/// description): a serve site's surface over its transport, or a hub's
/// stream rows, filtered by the roles the caller holds under that
/// exposure's role source.
pub fn description(
    rows: &SurfaceRows,
    schemas: &Schemas<'_>,
    exposure: &str,
    caller: &str,
    holds: &BTreeSet<String>,
) -> Result<J, String> {
    let mut book = Book::new(schemas);
    if let Some(serve) = rows.serves.iter().find(|sv| sv.name.as_deref() == Some(exposure)) {
        let t = serve.transport.as_ref().ok_or_else(|| format!("exposure `{exposure}` names no transport instance"))?;
        let surface = serve.surface.as_deref().unwrap_or("");
        let digest = rows.surface(surface).map_or(0, |s| s.digest);
        // The hubs at this exposure's listener.
        let hubs: Vec<&Hub> = rows
            .hubs
            .iter()
            .filter(|h| {
                // a hub the exposure's `http::Rest` mounts (GH #1780), or one
                // on its own listener at the same address
                h.mounted_on.as_deref() == Some(exposure)
                    || (h.mounted_on.is_none() && h.transport.address.is_some() && h.transport.address == t.address)
            })
            .collect();
        let required: BTreeSet<&str> = rows
            .rows_of(surface)
            .flat_map(|r| r.requires.iter())
            .chain(hubs.iter().flat_map(|h| h.streams.iter()).flat_map(|st| st.requires.iter()))
            .map(|(r, _)| r.as_str())
            .collect();
        let members: Vec<J> = rows
            .rows_of(surface)
            .filter(|r| holds_all(holds, &r.requires))
            .map(|r| member(r, &mut book, DOC_REFS))
            .collect();
        let streams: Vec<J> = hubs
            .iter()
            .flat_map(|h| h.streams.iter().map(move |st| (h, st)))
            .filter(|(_, st)| holds_all(holds, &st.requires))
            .map(|(h, st)| stream(st, &mut book, DOC_REFS, &h.transport.kind))
            .collect();
        return Ok(o(vec![
            ("description", J::Int(1)),
            ("exposure", s(&exposure_id(rows, serve))),
            ("name", s(exposure)),
            ("surface", s(surface)),
            ("digest", s(&digest_text(digest))),
            ("listener", listener(&t.kind, t.address.as_deref())),
            ("codec", s(&t.codec)),
            (
                "caller",
                o(vec![
                    ("principal", principal(caller, &t.kind)?),
                    ("roles", strs(holds.iter().map(String::as_str).filter(|r| required.contains(r)))),
                ]),
            ),
            ("members", J::Arr(members)),
            ("streams", J::Arr(streams)),
            ("outcomes", outcomes(&t.kind)?),
            ("schemas", book.render(DOC_REFS)),
            (
                "notes",
                o(vec![
                    ("authorization", s(NOTE_AUTHORIZATION)),
                    ("lifecycle", s(NOTE_LIFECYCLE)),
                    ("discovery", s(NOTE_DISCOVERY)),
                ]),
            ),
        ]));
    }
    if let Some(hub) = rows.hubs.iter().find(|h| h.transport.name.as_deref() == Some(exposure)) {
        let t = &hub.transport;
        let required: BTreeSet<&str> =
            hub.streams.iter().flat_map(|st| st.requires.iter()).map(|(r, _)| r.as_str()).collect();
        let streams: Vec<J> = hub
            .streams
            .iter()
            .filter(|st| holds_all(holds, &st.requires))
            .map(|st| stream(st, &mut book, DOC_REFS, &t.kind))
            .collect();
        return Ok(o(vec![
            ("description", J::Int(1)),
            ("exposure", s(&hub_id(hub))),
            ("name", s(exposure)),
            ("surface", J::Null),
            ("digest", s(&digest_text(hub.digest()))),
            ("listener", listener(&t.kind, t.address.as_deref())),
            ("codec", s(&t.codec)),
            (
                "caller",
                o(vec![
                    ("principal", principal(caller, &t.kind)?),
                    ("roles", strs(holds.iter().map(String::as_str).filter(|r| required.contains(r)))),
                ]),
            ),
            ("members", J::Arr(Vec::new())),
            ("streams", J::Arr(streams)),
            ("outcomes", outcomes(if t.kind == "udp" { "udp" } else { "ws" })?),
            ("schemas", book.render(DOC_REFS)),
            (
                "notes",
                o(vec![
                    ("authorization", s(HUB_AUTHORIZATION)),
                    ("lifecycle", s(HUB_LIFECYCLE)),
                    ("discovery", s(HUB_DISCOVERY)),
                ]),
            ),
        ]));
    }
    let mut names: Vec<&str> = rows
        .serves
        .iter()
        .filter_map(|sv| sv.name.as_deref())
        .chain(rows.hubs.iter().filter_map(|h| h.transport.name.as_deref()))
        .collect();
    names.sort_unstable();
    Err(format!(
        "the program serves no exposure named `{exposure}`; its exposures: {}",
        if names.is_empty() { "none".to_string() } else { names.join(", ") }
    ))
}

/// The pieces a hub serves its live description from (spec/api.md § The
/// description, a hub exposure's): everything of the document that does not
/// depend on the caller, as compact JSON, and what does, as parts a caller's
/// roles select. The runtime joins them in the document's key order:
/// `head`, the caller's principal, `,"roles":[…]}`, `,"members":[],"streams":[`,
/// the streams the caller may subscribe to, `],"outcomes":`, `outcomes`,
/// `,"schemas":{`, the schemas those streams reach, `},"notes":`, `notes`, `}`.
#[derive(Debug, Clone)]
pub struct HubPieces {
    /// The document up to and including `"caller":{"principal":`, its
    /// listener's address the `bind:` as written (empty when the bind is
    /// not a literal).
    pub head: String,
    /// `head` up to and including the listener's `"address":`, and from
    /// the end of that address on: the served description states the
    /// address the hub's listener was bound to between the two.
    pub head_pre: String,
    pub head_post: String,
    /// Each stream, in binding order.
    pub streams: Vec<String>,
    /// Each type a stream reaches, by name in bytes order: its name, its
    /// schema as `"Name":{…}`, and the streams that reach it (a bit each).
    pub types: Vec<(String, String, u64)>,
    pub outcomes: String,
    pub notes: String,
    /// The roles any stream requires, sorted: the roles a caller's `roles`
    /// can list.
    pub required: Vec<String>,
}

pub fn hub_pieces(hub: &Hub, schemas: &Schemas<'_>) -> HubPieces {
    let t = &hub.transport;
    let name = t.name.as_deref().unwrap_or("");
    // `listener(kind, address)`, split around the address
    let head_pre = format!(
        "{{\"description\":1,\"exposure\":{},\"name\":{},\"surface\":null,\"digest\":{},\"listener\":{{\"transport\":{},\"address\":",
        s(&hub_id(hub)).compact(),
        s(name).compact(),
        s(&digest_text(hub.digest())).compact(),
        s(&t.kind).compact(),
    );
    let head_post = format!("}},\"codec\":{},\"caller\":{{\"principal\":", s(&t.codec).compact());
    let head = format!("{head_pre}{}{head_post}", s(t.address.as_deref().unwrap_or("")).compact());
    let mut streams = Vec::new();
    let mut types: BTreeMap<String, (String, u64)> = BTreeMap::new();
    for (i, st) in hub.streams.iter().enumerate() {
        let mut book = Book::new(schemas);
        streams.push(stream(st, &mut book, DOC_REFS, &t.kind).compact());
        for (n, ts) in &book.types {
            let json = format!("{}:{}", s(n).compact(), type_schema(n, ts, DOC_REFS, schemas).compact());
            let e = types.entry(n.clone()).or_insert((json, 0));
            e.1 |= 1u64 << i;
        }
    }
    let required: BTreeSet<&str> =
        hub.streams.iter().flat_map(|st| st.requires.iter()).map(|(r, _)| r.as_str()).collect();
    HubPieces {
        head,
        head_pre,
        head_post,
        streams,
        types: types.into_iter().map(|(n, (j, m))| (n, j, m)).collect(),
        outcomes: outcomes(if t.kind == "udp" { "udp" } else { "ws" }).map(|j| j.compact()).unwrap_or_default(),
        notes: o(vec![
            ("authorization", s(HUB_AUTHORIZATION)),
            ("lifecycle", s(HUB_LIFECYCLE)),
            ("discovery", s(HUB_DISCOVERY)),
        ])
        .compact(),
        required: required.into_iter().map(str::to_string).collect(),
    }
}

// ---- the projections of one surface (GH #1107's forms, over the rows) ----

fn surface_members<'r>(rows: &'r SurfaceRows, surface: &'r str) -> Result<(u64, Vec<&'r Row>), String> {
    let sf = rows.surface(surface).ok_or_else(|| {
        let names: Vec<&str> = rows.surfaces.iter().map(|s| s.name.as_str()).collect();
        format!(
            "the program declares no surface `{surface}`; its surfaces: {}",
            if names.is_empty() { "none".to_string() } else { names.join(", ") }
        )
    })?;
    Ok((sf.digest, rows.rows_of(surface).collect()))
}

fn requires_text(row: &Row) -> String {
    let roles: Vec<&str> = row.requires.iter().map(|(r, _)| r.as_str()).collect();
    if roles.is_empty() {
        "Requires no role".to_string()
    } else {
        format!("Requires {} under the exposure's role source", roles.join(", "))
    }
}

/// The component the generator adds for a refusal's body. Every component
/// that is not a user type is under `hale.`: the dot is legal in a
/// component name and impossible in a Hale identifier, so no type of the
/// program collides with it.
const REFUSAL: &str = "hale.Refusal";

/// The OpenAPI 3.1 form of a surface: `POST /call/<member>` per row, the
/// body its request, `200` its response, `422` its handler error, `500`
/// the server error, the refusals by their statuses; the digest in
/// `info` and as the `Hale-Surface-Digest` header a request may carry;
/// one server, the relative `/`, since where an exposure listens is a
/// deployment fact the document cannot know, and a linter refuses a
/// document with no `servers` (`no-empty-servers`).
pub fn openapi(rows: &SurfaceRows, schemas: &Schemas<'_>, surface: &str) -> Result<J, String> {
    const REFS: &str = "#/components/schemas/";
    let (digest, members) = surface_members(rows, surface)?;
    let mut book = Book::new(schemas);
    let content = |schema: J| ("content".to_string(), o(vec![("application/json", o(vec![("schema", schema)]))]));
    let refusal = |what: &str| {
        J::Obj(vec![("description".to_string(), s(what)), content(o(vec![("$ref", s(&format!("{REFS}{REFUSAL}")))]))])
    };
    let mut paths: Vec<(String, Vec<(String, J)>)> = Vec::new();
    for row in members {
        let Handled::Fn(h) = &row.handler else { continue };
        // a row with a route is served there (`http::Rest`); one without is
        // the member's `POST /call/<member>`
        let route = row.route.as_ref().and_then(|r| crate::rest_routes::parse(r).ok());
        let mut parameters = vec![o(vec![
            ("name", s("Hale-Surface-Digest")),
            ("in", s("header")),
            ("required", J::Bool(false)),
            ("schema", o(vec![("type", s("string")), ("const", s(&digest_text(digest)))])),
        ])];
        let fields = h.request.as_ref().map(|r| schemas.request_fields(&r.te)).unwrap_or_default();
        let json_of = |k: char| match k {
            'i' => "integer",
            'f' => "number",
            'b' => "boolean",
            _ => "string",
        };
        let mut bound_in_path: Vec<String> = Vec::new();
        if let Some(r) = &route {
            for name in r.params() {
                bound_in_path.push(name.to_string());
                let kind = fields.iter().find(|(n, _)| n == name).map_or('s', |(_, k)| *k);
                parameters.insert(
                    0,
                    o(vec![
                        ("name", s(name)),
                        ("in", s("path")),
                        ("required", J::Bool(true)),
                        ("schema", o(vec![("type", s(json_of(kind)))])),
                    ]),
                );
            }
        }
        // a method without a body takes the rest of the request's scalar
        // fields in the query
        let bodyless = route.as_ref().is_some_and(|r| r.method == "GET" || r.method == "DELETE");
        if bodyless {
            for (name, kind) in &fields {
                if !bound_in_path.contains(name) {
                    parameters.push(o(vec![
                        ("name", s(name)),
                        ("in", s("query")),
                        ("required", J::Bool(false)),
                        ("schema", o(vec![("type", s(json_of(*kind)))])),
                    ]));
                }
            }
        }
        // GH #1674: a documented row's doc is its summary (the first line)
        // and its description (the rest), the authorization note after it
        let authorizes = format!("{}; the server still authorizes every request.", requires_text(row));
        let doc = hale_syntax::ast::Doc(row.doc.clone());
        let (summary, description) = match doc.summary() {
            Some(first) => (first.to_string(), doc.rest().map_or(authorizes.clone(), |rest| format!("{rest}\n\n{authorizes}"))),
            None => (format!("rpc {}", row.member), authorizes),
        };
        let mut op = vec![
            ("operationId".to_string(), s(&row.member)),
            ("summary".to_string(), s(&summary)),
            ("description".to_string(), s(&description)),
            ("parameters".to_string(), J::Arr(parameters)),
        ];
        if let (Some(req), false) = (&h.request, bodyless) {
            let schema = field_schema(&book.type_ref(&req.te), REFS, schemas);
            let mut body = vec![("required".to_string(), J::Bool(true)), content(schema)];
            if let Some(d) = &h.request_doc {
                body.insert(0, ("description".to_string(), s(d)));
            }
            op.push(("requestBody".to_string(), J::Obj(body)));
        }
        let mut responses = Vec::new();
        let mut ok = vec![("description".to_string(), s("result: the handler returned"))];
        if let Some(t) = &h.response {
            ok.push(content(field_schema(&book.type_ref(&t.te), REFS, schemas)));
        }
        let ok = J::Obj(ok);
        let ok_status = route.as_ref().map_or(200, |r| r.status);
        responses.push((ok_status.to_string(), ok));
        if route.is_some() {
            responses.push(("404".to_string(), refusal("no route serves the path (refusal: not_found)")));
            responses.push(("405".to_string(), refusal("the path takes other methods, named in Allow (refusal: method_not_allowed)")));
        }
        for (status, what) in [
            ("400", "refusal: malformed"),
            ("401", "refusal: unauthenticated"),
            ("403", "refusal: unauthorized"),
            ("409", "refusal: digest_mismatch"),
        ] {
            responses.push((status.to_string(), refusal(what)));
        }
        let mut classed: Vec<(u16, String, J)> = Vec::new();
        if let (Some(e), false) = (&h.error, h.server_error) {
            let fs = book.type_ref(&e.te);
            let schema = field_schema(&fs, REFS, schemas);
            responses.push((
                "422".to_string(),
                J::Obj(vec![("description".to_string(), s(&format!("handler error: {}", schemas.show(e)))), content(schema.clone())]),
            ));
            // a variant's error class answers with its class's status
            // (spec/api.md § Error classes)
            if let FieldSchema::Enum { classes, .. } = &fs {
                for c in crate::surfaces::ERROR_CLASSES.iter().filter(|c| c.http != 422) {
                    let vs: Vec<&str> = classes.iter().filter(|(_, w)| w == c.word).map(|(v, _)| v.as_str()).collect();
                    if !vs.is_empty() {
                        let what = format!("handler error: {} ({}, @{})", schemas.show(e), vs.join(", "), c.word);
                        classed.push((c.http, what, schema.clone()));
                    }
                }
            }
        }
        responses.push(("429".to_string(), refusal("refusal: full")));
        if h.server_error {
            responses.push(("500".to_string(), refusal("server error: the handler violated (ClosureViolation)")));
        }
        responses.push(("503".to_string(), refusal("refusal: shutting_down, unavailable")));
        for (status, what, schema) in classed {
            let key = status.to_string();
            match responses.iter_mut().find(|(k, _)| *k == key) {
                // a refusal answers with the status too: either body
                Some((_, J::Obj(have))) => {
                    let said = match have.iter().find(|(k, _)| k == "description") {
                        Some((_, J::Str(d))) => d.clone(),
                        _ => String::new(),
                    };
                    *have = vec![
                        ("description".to_string(), s(&format!("{said}; or {what}"))),
                        // `anyOf`: a handler error's body may also match the
                        // refusal's schema (a variant `refusal`), and the
                        // `Hale-Error-Class` header tells them apart, not the body
                        content(o(vec![("anyOf", J::Arr(vec![o(vec![("$ref", s(&format!("{REFS}{REFUSAL}")))]), schema]))])),
                    ];
                }
                _ => responses.push((key, J::Obj(vec![("description".to_string(), s(&what)), content(schema)]))),
            }
        }
        responses.sort_by_key(|(k, _)| k.parse::<u16>().unwrap_or(u16::MAX));
        op.push(("responses".to_string(), J::Obj(responses)));
        op.push(("security".to_string(), J::Arr(vec![o(vec![("bearer", J::Arr(Vec::new()))])])));
        op.push(("x-hale-requires".to_string(), strs(row.requires.iter().map(|(r, _)| r.as_str()))));
        let (path, method) = match &route {
            Some(r) => (
                if r.segs.is_empty() {
                    "/".to_string()
                } else {
                    r.segs
                        .iter()
                        .map(|g| match g {
                            crate::rest_routes::Seg::Lit(l) => format!("/{l}"),
                            crate::rest_routes::Seg::Param(p) => format!("/{{{p}}}"),
                        })
                        .collect()
                },
                r.method.to_lowercase(),
            ),
            None => (format!("/call/{}", row.member), "post".to_string()),
        };
        match paths.iter_mut().find(|(p, _)| *p == path) {
            Some((_, item)) => item.push((method, J::Obj(op))),
            None => paths.push((path, vec![(method, J::Obj(op))])),
        }
    }
    let served = if rows.rows_of(surface).any(|r| r.route.is_some()) {
        "POST /call/<member> for a row that declares no route, the declared METHOD /path (http::Rest) for one that does"
    } else {
        "POST /call/<member>"
    };
    let paths: Vec<(String, J)> = paths.into_iter().map(|(p, item)| (p, J::Obj(item))).collect();
    let mut component_schemas = match book.render(REFS) {
        J::Obj(p) => p,
        _ => Vec::new(),
    };
    // The body of a refusal and of the server error, as the HTTP
    // transport sends it: `{"refusal": {"kind": …, …}}`.
    component_schemas.push((
        REFUSAL.to_string(),
        o(vec![
            ("type", s("object")),
            (
                "properties",
                o(vec![(
                    "refusal",
                    o(vec![
                        ("type", s("object")),
                        (
                            "properties",
                            o(vec![
                                ("kind", o(vec![("type", s("string"))])),
                                ("reason", o(vec![("type", s("string"))])),
                                ("served", o(vec![("type", s("string"))])),
                                ("requires", o(vec![("type", s("array")), ("items", o(vec![("type", s("string"))]))])),
                            ]),
                        ),
                        ("required", strs(["kind"])),
                    ]),
                )]),
            ),
            ("required", strs(["refusal"])),
        ]),
    ));
    Ok(o(vec![
        ("openapi", s("3.1.0")),
        (
            "info",
            o(vec![
                ("title", s(&format!("{surface} surface"))),
                ("version", s(&digest_text(digest))),
                (
                    "description",
                    s(&format!(
                        "{}The surface {surface} over HTTP (spec/api.md § Outcomes): {served}, the body by \
                         the JSON codec. {NOTE_AUTHORIZATION}; {NOTE_LIFECYCLE}.",
                        // GH #1674: the surface's own doc first
                        rows.surface(surface).and_then(|sf| sf.doc.as_deref()).map_or(String::new(), |d| format!("{d}\n\n"))
                    )),
                ),
                ("x-hale-surface", s(surface)),
                ("x-hale-digest", s(&digest_text(digest))),
            ]),
        ),
        (
            "servers",
            J::Arr(vec![o(vec![
                ("url", s("/")),
                (
                    "description",
                    s("The exposure serving this surface: a deployment fact the document does not carry, so every path is relative to where it listens."),
                ),
            ])]),
        ),
        ("paths", J::Obj(paths)),
        (
            "components",
            o(vec![
                ("schemas", J::Obj(component_schemas)),
                ("securitySchemes", o(vec![("bearer", o(vec![("type", s("http")), ("scheme", s("bearer"))]))])),
            ]),
        ),
    ]))
}

/// The JSON Schema form of a surface: every type its rows name under
/// `$defs`, and each member's request, response and error by reference.
pub fn json_schema(rows: &SurfaceRows, schemas: &Schemas<'_>, surface: &str) -> Result<J, String> {
    const REFS: &str = "#/$defs/";
    let (digest, members) = surface_members(rows, surface)?;
    let mut book = Book::new(schemas);
    let members: Vec<(String, J)> = members.into_iter().map(|r| (r.member.clone(), member(r, &mut book, REFS))).collect();
    let mut head = vec![
        ("$schema", s("https://json-schema.org/draft/2020-12/schema")),
        ("$id", s(&format!("urn:hale:surface:{surface}@{}", digest_text(digest)))),
        ("title", s(&format!("{surface} surface"))),
    ];
    // GH #1674: the surface's doc
    if let Some(d) = rows.surface(surface).and_then(|sf| sf.doc.as_deref()) {
        head.push(("description", s(d)));
    }
    head.extend(vec![
        ("x-hale-surface", s(surface)),
        ("x-hale-digest", s(&digest_text(digest))),
        ("x-hale-members", J::Obj(members)),
        ("$defs", book.render(REFS)),
    ]);
    Ok(o(head))
}

/// One identifier of a member in a tool name: itself, unless it holds `__`
/// or starts or ends with `_` (which would read as, or run into, the `__`
/// that joins the two), when each `_` is written `_-`. A `-` cannot occur
/// in an identifier, so the names of two members never collide. The
/// stdlib's `__api_mcp_ident` is the same function.
fn tool_ident(id: &str) -> String {
    if id.contains("__") || id.starts_with('_') || id.ends_with('_') {
        id.replace('_', "_-")
    } else {
        id.to_string()
    }
}

/// A tool name: the member with `::` spelled `__`.
pub fn tool_name(member: &str) -> String {
    match member.split_once("::") {
        Some((recv, method)) => format!("{}__{}", tool_ident(recv), tool_ident(method)),
        None => member.to_string(),
    }
}

/// The MCP form of a surface: every row a tool, its input schema the
/// request's, self-contained (the types it reaches under `$defs`).
pub fn mcp(rows: &SurfaceRows, schemas: &Schemas<'_>, surface: &str) -> Result<J, String> {
    let (digest, members) = surface_members(rows, surface)?;
    let mut tools = Vec::new();
    for row in members {
        let Handled::Fn(h) = &row.handler else { continue };
        let input = tool_input(schemas, h);
        let returns = h.response.as_ref().map_or("nothing".to_string(), |t| schemas.show(t));
        let fails = match (&h.error, h.server_error) {
            (_, true) => "; a violation is the server error".to_string(),
            (Some(e), false) => format!("; its failure is the handler error {}", schemas.show(e)),
            (None, false) => String::new(),
        };
        tools.push(o(vec![
            ("name", s(&tool_name(&row.member))),
            (
                "description",
                s(&format!(
                    "{}rpc {} of {surface}: returns {returns}{fails}. {}; the server still authorizes every request.",
                    // GH #1674: the row's doc first
                    row.doc.as_deref().map_or(String::new(), |d| format!("{d}\n\n")),
                    row.member,
                    requires_text(row)
                )),
            ),
            ("inputSchema", input),
            ("x-hale-requires", strs(row.requires.iter().map(|(r, _)| r.as_str()))),
        ]));
    }
    Ok(o(vec![
        ("x-hale-surface", s(surface)),
        ("x-hale-digest", s(&digest_text(digest))),
        ("tools", J::Arr(tools)),
        ("notes", o(vec![("authorization", s(NOTE_AUTHORIZATION)), ("lifecycle", s(NOTE_LIFECYCLE))])),
    ]))
}

/// A tool's input schema: the request's, self-contained (a type it reaches
/// under `$defs`), an empty object for none.
fn tool_input(schemas: &Schemas<'_>, h: &crate::surfaces::Handler) -> J {
    const REFS: &str = "#/$defs/";
    let mut book = Book::new(schemas);
    match &h.request {
        Some(req) => match book.type_ref(&req.te) {
            FieldSchema::Ref(name) => {
                // GH #1674: the request's parameter's doc over its type's
                let root = book.types.get(&name).map(|t| described(type_schema(&name, t, REFS, schemas), h.request_doc.as_deref()));
                let mut root = match root {
                    Some(J::Obj(p)) => p,
                    _ => Vec::new(),
                };
                let defs: Vec<(String, J)> = book
                    .types
                    .iter()
                    .filter(|(k, _)| **k != name)
                    .map(|(k, t)| (k.clone(), type_schema(k, t, REFS, schemas)))
                    .collect();
                if !defs.is_empty() {
                    root.push(("$defs".to_string(), J::Obj(defs)));
                }
                J::Obj(root)
            }
            // An MCP tool's input is an object: a request that is not
            // one is wrapped under its parameter's name, and the
            // transport unwraps it before decoding by shape.
            other => {
                let param = h.params.first().map_or("request", |p| p.0.as_str());
                o(vec![
                    ("type", s("object")),
                    ("properties", o(vec![(param, described(field_schema(&other, REFS, schemas), h.request_doc.as_deref()))])),
                    ("required", strs([param])),
                ])
            }
        },
        None => o(vec![("type", s("object")), ("properties", J::Obj(Vec::new()))]),
    }
}

/// The tools a leg acting as `held` is given of `surface` (spec/api.md §
/// Calling a surface): one per row those roles admit (a row that requires
/// none, or whose every required role one of them holds, a role holding
/// each role it `includes`), named `<Surface>.<row>`, the row as the
/// surface's client names its method (`Shelf.create_item`,
/// `Shop.orders_place`), so two surfaces' tools never share a name. Each
/// has the MCP form's input schema. `confer` is each role's conferring
/// roles (`rpc_expand::conferring`).
pub fn leg_tools(
    rows: &SurfaceRows,
    schemas: &Schemas<'_>,
    surface: &str,
    held: &[String],
    confer: &BTreeMap<String, Vec<String>>,
) -> Result<J, String> {
    let (digest, members) = surface_members(rows, surface)?;
    let holds = |role: &str| confer.get(role).is_some_and(|c| c.iter().any(|h| held.contains(h)));
    let mut tools = Vec::new();
    for row in members {
        let Handled::Fn(h) = &row.handler else { continue };
        if !row.requires.iter().all(|(r, _)| holds(r)) {
            continue;
        }
        let method = if row.signature { row.member.clone() } else { crate::api_names::snake(&row.member) };
        let returns = h.response.as_ref().map_or("nothing".to_string(), |t| schemas.show(t));
        tools.push(o(vec![
            ("name", s(&format!("{surface}.{method}"))),
            (
                "description",
                s(&format!(
                    "{}rpc {} of {surface}: returns {returns}. {}.",
                    row.doc.as_deref().map_or(String::new(), |d| format!("{d}\n\n")),
                    row.member,
                    requires_text(row)
                )),
            ),
            ("inputSchema", tool_input(schemas, h)),
            ("x-hale-member", s(&row.member)),
            ("x-hale-requires", strs(row.requires.iter().map(|(r, _)| r.as_str()))),
        ]));
    }
    Ok(o(vec![
        ("x-hale-surface", s(surface)),
        ("x-hale-digest", s(&digest_text(digest))),
        ("x-hale-roles", strs(held.iter().map(String::as_str))),
        ("tools", J::Arr(tools)),
    ]))
}

// ---- the client model (GH #1417, R8a) ----

/// What a member's failure is, as a client types it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientError {
    /// The handler declares no error type.
    None,
    /// `ClosureViolation`: a violation is the server error, and the
    /// handler error has no schema.
    Server,
    /// The handler error's schema.
    Type(FieldSchema),
}

/// One member as a generated client sees it: the row's shapes, nothing
/// of the locus behind it.
#[derive(Debug, Clone)]
pub struct ClientMember {
    pub name: String,
    /// The member's digest (`fnv1a64:…`), which a call names so that the
    /// surface may gain members without refusing it; "" where no call is
    /// made (a gRPC descriptor's model).
    pub digest: String,
    pub request: Option<FieldSchema>,
    pub response: Option<FieldSchema>,
    pub error: ClientError,
    pub requires: Vec<String>,
    /// GH #1674: the row's doc comment (or its handler's).
    pub doc: Option<String>,
}

/// One stream row of a hub, as a generated client subscribes to it.
#[derive(Debug, Clone)]
pub struct ClientStream {
    /// The topic's name on the wire.
    pub topic: String,
    /// What a client's declarations for the stream are named from: the
    /// topic's name, or, where hubs of the program each have a stream of
    /// that name, the hub's and the topic's (`feed.Ticks`: `FeedTicksEvent`).
    pub name: String,
    pub payload: Option<FieldSchema>,
    pub requires: Vec<String>,
    /// The hub's exposure name.
    pub hub: String,
    /// The hub's stream digest.
    pub hub_digest: String,
}

/// Names each stream's declarations ([`ClientStream::name`]), so that every
/// one is an identifier no other declaration of the client has. A topic's
/// name that one hub streams is the stream's; one that several do takes the
/// hub's name first, as an identifier (`24h` is `Hub24h`; a topic `_24h` of
/// one hub's is `Topic24h`). A name whose
/// declarations (`FillsEvent`, `FillsSubscription`, `subscribeFills`) another
/// has, a type of the program (`types`), an rpc (`members`) or a stream, takes
/// a count after it: `far-off` and `far_off` are `FarOffTicks` and
/// `FarOffTicks2`. Bare names are given first, so a topic `LibTicks` keeps its
/// own beside a qualified `lib.Ticks`; within each half the streams come in
/// the order of their hubs' names, so the names are the same on every run.
fn name_streams(streams: &mut [ClientStream], types: &BTreeSet<String>, members: &[&str]) {
    use crate::api_names::{camel, event, lower_camel, outcome, subscribe_fn, subscription};
    let mut hubs_of: BTreeMap<String, usize> = BTreeMap::new();
    for s in streams.iter() {
        *hubs_of.entry(s.topic.clone()).or_default() += 1;
    }
    let mut taken = types.clone();
    for m in members {
        taken.insert(outcome(m));
        // a TypeScript or JavaScript client's member fn (`ordersPlace`)
        taken.insert(lower_camel(m));
    }
    let bare = |s: &ClientStream| hubs_of[&s.topic] == 1 && !s.topic.contains('.');
    let mut order: Vec<usize> = (0..streams.len()).collect();
    order.sort_by_key(|i| !bare(&streams[*i]));
    for i in order {
        let s = &mut streams[i];
        // what a name spells starts with a letter: `camel` drops a leading `_`
        let lettered = |prefix: &str, name: String| {
            if camel(&name).starts_with(|c: char| c.is_ascii_alphabetic()) { name } else { format!("{prefix}{name}") }
        };
        let base = if hubs_of[&s.topic] == 1 {
            lettered("Topic", s.topic.clone())
        } else {
            let hub: String = s.hub.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
            format!("{}.{}", lettered("Hub", hub), s.topic)
        };
        let declared = |name: &str| [event(name), subscription(name), subscribe_fn(name)];
        let mut name = base.clone();
        let mut n = 1;
        while declared(&name).iter().any(|d| taken.contains(d)) {
            n += 1;
            name = format!("{base}_{n}");
        }
        taken.extend(declared(&name));
        s.name = name;
    }
}

/// The rows of one surface and the streams of the program's hubs: what
/// both client generators read. A generator is a pure function of this
/// value, so two runs, and two checkouts of one program, generate the
/// same bytes.
#[derive(Debug, Clone)]
pub struct ClientModel {
    pub surface: String,
    pub digest: String,
    pub members: Vec<ClientMember>,
    /// Every struct a member or stream names, by its document name.
    pub types: BTreeMap<String, TypeSchema>,
    pub streams: Vec<ClientStream>,
    /// GH #1674: the doc comments of every documented type the members and
    /// streams name (a struct of `types`, or an enum), by document name.
    pub docs: BTreeMap<String, crate::surfaces::TypeDocs>,
}

impl ClientModel {
    /// The docs of the type a document names `name`.
    pub fn docs_of(&self, name: &str) -> Option<&crate::surfaces::TypeDocs> {
        self.docs.get(name)
    }
}

pub fn client_model(rows: &SurfaceRows, schemas: &Schemas<'_>, surface: &str) -> Result<ClientModel, String> {
    let (digest, members) = surface_members(rows, surface)?;
    let mut book = Book::new(schemas);
    let mut out = Vec::new();
    for row in members {
        let Handled::Fn(h) = &row.handler else { continue };
        let request = h.request.as_ref().map(|t| book.type_ref(&t.te));
        let response = h.response.as_ref().map(|t| book.type_ref(&t.te));
        let error = match (&h.error, h.server_error) {
            (_, true) => ClientError::Server,
            (Some(e), false) => ClientError::Type(book.type_ref(&e.te)),
            (None, false) => ClientError::None,
        };
        out.push(ClientMember {
            name: row.member.clone(),
            digest: digest_text(row.member_digest()),
            request,
            response,
            error,
            requires: row.requires.iter().map(|(r, _)| r.clone()).collect(),
            doc: row.doc.clone(),
        });
    }
    let mut streams = Vec::new();
    for hub in hubs_by_name(rows) {
        for st in hub.streams.iter().filter(|st| st.direction == "out") {
            streams.push(ClientStream {
                topic: st.topic.clone(),
                name: st.topic.clone(),
                payload: st.payload.as_ref().map(|p| book.type_ref(&p.te)),
                requires: st.requires.iter().map(|(r, _)| r.clone()).collect(),
                hub: hub.transport.name.clone().unwrap_or_default(),
                hub_digest: digest_text(hub.digest()),
            });
        }
    }
    let members: Vec<&str> = out.iter().map(|m| m.name.as_str()).collect();
    name_streams(&mut streams, &schemas.declared_idents(), &members);
    // the docs of the records collected and of every enum reached through them
    let mut docs = BTreeMap::new();
    let mut note = |name: &str| {
        if let Some(d) = schemas.docs(name) {
            docs.insert(name.to_string(), d.clone());
        }
    };
    fn enums<'f>(f: &'f FieldSchema, out: &mut Vec<&'f str>) {
        match f {
            FieldSchema::Enum { name, variants, .. } => {
                out.push(name);
                for (_, vs) in variants {
                    for v in vs {
                        enums(v, out);
                    }
                }
            }
            FieldSchema::List { items, .. } => enums(items, out),
            FieldSchema::Nullable { inner, .. } => enums(inner, out),
            FieldSchema::Map { value, of, .. } => {
                for (_, f) in &value.properties {
                    enums(f, out);
                }
                if let Some((_, f)) = of {
                    enums(f, out);
                }
            }
            _ => {}
        }
    }
    let mut reached: Vec<&str> = Vec::new();
    for (name, t) in &book.types {
        reached.push(name);
        for (_, f) in &t.properties {
            enums(f, &mut reached);
        }
    }
    for m in &out {
        for f in m.request.iter().chain(&m.response) {
            enums(f, &mut reached);
        }
        if let ClientError::Type(f) = &m.error {
            enums(f, &mut reached);
        }
    }
    for st in &streams {
        if let Some(f) = &st.payload {
            enums(f, &mut reached);
        }
    }
    for name in reached {
        note(name);
    }
    Ok(ClientModel { surface: surface.to_string(), digest: digest_text(digest), members: out, types: book.types, streams, docs })
}

/// The `.proto` of a surface (R8b): a pure function of its rows, and the file
/// the gRPC transport's `application/grpc+proto` speaks.
pub fn proto(rows: &SurfaceRows, schemas: &Schemas<'_>, surface: &str) -> Result<String, String> {
    let model = client_model(rows, schemas, surface)?;
    Ok(crate::proto_gen::from_model(&model)?.text())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The printer writes what `serde_json::to_string_pretty` writes for
    /// the same value, keys in the order given.
    #[test]
    fn the_printer_is_serde_jsons_pretty_form() {
        let doc = o(vec![
            ("a", J::Int(1)),
            ("b", strs(["x", "y\"z"])),
            ("c", J::Obj(Vec::new())),
            ("d", J::Arr(Vec::new())),
            ("e", o(vec![("f", J::Null), ("g", J::Bool(false))])),
            ("h", s("tab\there\u{1}")),
        ]);
        let expect = serde_json::json!({
            "a": 1, "b": ["x", "y\"z"], "c": {}, "d": [], "e": { "f": null, "g": false }, "h": "tab\there\u{1}"
        });
        assert_eq!(doc.pretty(), serde_json::to_string_pretty(&expect).unwrap() + "\n");
    }
}

#[cfg(test)]
mod stream_name_tests {
    use super::*;

    fn named(rows: &[(&str, &str)], types: &[&str]) -> Vec<String> {
        beside(rows, types, &[])
    }

    fn beside(rows: &[(&str, &str)], types: &[&str], members: &[&str]) -> Vec<String> {
        let mut streams: Vec<ClientStream> = rows
            .iter()
            .map(|(hub, topic)| ClientStream {
                topic: topic.to_string(),
                name: topic.to_string(),
                payload: None,
                requires: Vec::new(),
                hub: hub.to_string(),
                hub_digest: String::new(),
            })
            .collect();
        name_streams(&mut streams, &types.iter().map(|t| t.to_string()).collect(), members);
        streams.iter().map(|s| crate::api_names::event(&s.name)).collect()
    }

    #[test]
    fn a_stream_s_declarations_are_valid_and_its_own() {
        // one hub's topic keeps its bare name, whatever the hub is called
        assert_eq!(named(&[("24h", "Ticks"), ("near", "Alone")], &[]), ["TicksEvent", "AloneEvent"]);
        assert_eq!(named(&[("far", "Ticks"), ("near", "Ticks")], &[]), ["FarTicksEvent", "NearTicksEvent"]);
        // a name that starts no identifier, or holds nothing of one
        assert_eq!(named(&[("--", "Ticks"), ("24h", "Ticks")], &[]), ["HubTicksEvent", "Hub24hTicksEvent"]);
        // two hubs whose names spell one identifier
        assert_eq!(named(&[("far-off", "Ticks"), ("far_off", "Ticks")], &[]), ["FarOffTicksEvent", "FarOffTicks2Event"]);
        // another topic's declarations, and a type of the program's
        assert_eq!(
            named(&[("far", "Ticks"), ("near", "FarTicks"), ("near", "Ticks")], &["NearTicksEvent"]),
            ["FarTicks2Event", "FarTicksEvent", "NearTicks2Event"]
        );
        // a qualified topic beside a bare one that spells it, whichever comes first
        assert_eq!(
            named(&[("near", "lib.Ticks"), ("near", "LibTicks"), ("near", "Ticks")], &[]),
            ["LibTicks2Event", "LibTicksEvent", "TicksEvent"]
        );
        // an rpc whose TypeScript fn is `subscribeFarTicks`
        assert_eq!(
            beside(&[("far", "Ticks"), ("near", "Ticks")], &[], &["Subscribe::far_ticks"]),
            ["FarTicks2Event", "NearTicksEvent"]
        );
        // a topic that spells no identifier once its `_` is dropped, bare or qualified
        assert_eq!(
            named(&[("near", "_24hTicks"), ("near", "_24h.Ticks"), ("far", "_7"), ("near", "_7")], &[]),
            ["Topic24hTicksEvent", "Topic24hTicks2Event", "Far7Event", "Near7Event"]
        );
        // a bare topic too
        assert_eq!(beside(&[("near", "Fills")], &[], &["Subscribe::fills"]), ["Fills2Event"]);
    }
}
