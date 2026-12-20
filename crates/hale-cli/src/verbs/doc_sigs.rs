//! `hale doc --sigs`: a seed's public surface as a terse outline, one
//! declaration per line, with no prose. The full reference renders every
//! `///` paragraph and a Markdown heading per entry; an agent looking for
//! the signatures of a vendored package wants the declarations as
//! written and nothing else (a downstream handoff measured 35–45% of
//! exploration turns spent on exactly that).
//!
//! Each declaration is its own source text, comments stripped and
//! whitespace collapsed, so a field's default, a `?`, a tag, a decorator
//! and an effect read as they were written. Bodies are dropped: a fn
//! ends at its `{`, a locus keeps its `params` and `bus` blocks and its
//! method heads. What the compiler writes for a declaration (an enum's
//! `E::parse` / `E::name` / `E::index` / `E::variants`, a `@form`'s
//! methods, the `has_x` flag of an `x?` field) is one `//` line under
//! it, so nobody greps for a surface the source never spells.

use hale_lsp as lsp;
use hale_syntax::ast::{
    ConstitutionDecl, EnumVariant, FieldOptional, FnDecl, LocusDecl, LocusMember, Program, StructField,
    TopDecl, TypeDecl, TypeDeclBody,
};
use std::collections::BTreeMap;

/// The seed's types by name, across all its files: what a `@form`'s cell
/// resolves to, so a method its cell cannot take is not advertised.
#[derive(Default)]
pub(crate) struct SeedShapes {
    types: BTreeMap<String, Shape>,
}

enum Shape {
    /// A record's fields: name and type as written.
    Record(Vec<(String, String)>),
    /// An alias, or a scalar over its base: the type it stands for.
    Over(String),
    /// A unit-dialect scalar (`quantity`, `distinct`, ...), which counts
    /// as `Int` for `bump`.
    Scalar(String),
    Enum,
}

/// What a cell type resolves to, as far as the seed can tell.
enum Cell {
    Known(String),
    /// A record of the seed.
    Record(Vec<(String, String)>),
    /// An enum of the seed, or a builtin with no ordering.
    Unordered,
    /// A generic parameter or a type from outside the seed.
    Unknown,
}

impl SeedShapes {
    pub(crate) fn add(&mut self, program: &Program) {
        for item in &program.items {
            let TopDecl::Type(t) = item else { continue };
            let shape = match &t.body {
                // every field the record holds, an `x?`'s flags included,
                // as the checker counts them
                TypeDeclBody::Struct(fields) => Shape::Record(
                    fields
                        .iter()
                        .map(|f| (f.name.name.clone(), lsp::type_expr_str(&f.ty)))
                        .collect(),
                ),
                TypeDeclBody::Enum(_) => Shape::Enum,
                TypeDeclBody::Alias(inner) => Shape::Over(lsp::type_expr_str(inner)),
                TypeDeclBody::Scalar(sc) => Shape::Scalar(lsp::type_expr_str(&sc.base)),
            };
            self.types.insert(t.name.name.clone(), shape);
        }
    }

    /// `ty` through the seed's aliases and scalars.
    fn resolve(&self, ty: &str) -> Cell {
        let mut ty = ty.to_string();
        for _ in 0..16 {
            if matches!(ty.as_str(), "Int" | "Float" | "String") {
                return Cell::Known(ty);
            }
            match self.types.get(&ty) {
                Some(Shape::Over(t)) | Some(Shape::Scalar(t)) => ty = t.clone(),
                Some(Shape::Record(fields)) => return Cell::Record(fields.clone()),
                Some(Shape::Enum) => return Cell::Unordered,
                None if is_unordered_builtin(&ty) => return Cell::Unordered,
                None => return Cell::Unknown,
            }
        }
        Cell::Unknown
    }

    /// Whether `ty` counts as `bump`'s counter: `Int`, or a scalar type.
    fn counts(&self, ty: &str) -> bool {
        ty == "Int" || matches!(self.types.get(ty), Some(Shape::Scalar(_)))
    }
}

/// The builtins a vec does not sort by itself (only `Int`, `Float` and
/// `String` order without a comparator).
fn is_unordered_builtin(ty: &str) -> bool {
    matches!(
        ty,
        "Bool" | "Bytes" | "Char" | "I8" | "I16" | "I32" | "I64" | "U8" | "U16" | "U32" | "U64" | "F32" | "U256"
            | "I256"
    ) || ty.starts_with('[')
        || ty.starts_with('(')
}

/// One declaration of the outline: its head, the lines inside it (a
/// locus's params, bus and methods) and the compiler-written surfaces,
/// one item each.
pub(crate) struct SigEntry {
    pub(crate) kind: &'static str,
    pub(crate) name: String,
    pub(crate) signature: String,
    pub(crate) members: Vec<String>,
    pub(crate) generated: Vec<String>,
}

impl SigEntry {
    /// The entry as outline text, members indented under a braced head.
    pub(crate) fn render(&self, out: &mut String) {
        if self.members.is_empty() {
            out.push_str(&self.signature);
            out.push('\n');
            if !self.generated.is_empty() {
                out.push_str(&format!("  // generated: {}\n", self.generated.join(", ")));
            }
            return;
        }
        out.push_str(&self.signature);
        out.push_str(" {\n");
        for m in &self.members {
            out.push_str(&format!("  {m}\n"));
        }
        if !self.generated.is_empty() {
            out.push_str(&format!("  // generated: {}\n", self.generated.join(", ")));
        }
        out.push_str("}\n");
    }

    pub(crate) fn to_json(&self, file: Option<&str>) -> serde_json::Value {
        let mut v = serde_json::json!({
            "kind": self.kind,
            "name": self.name,
            "signature": self.signature,
        });
        if let Some(f) = file {
            v["file"] = serde_json::Value::String(f.to_string());
        }
        if !self.members.is_empty() {
            v["members"] = serde_json::json!(self.members);
        }
        if !self.generated.is_empty() {
            v["generated"] = serde_json::json!(self.generated);
        }
        v
    }
}

/// Internal names (`__x`) and the entry point are no part of a surface.
fn internal(name: &str) -> bool {
    name.starts_with("__")
}

/// Every public top-level declaration of one parsed file, in source order.
pub(crate) fn sig_entries_for(src: &str, program: &Program, shapes: &SeedShapes) -> Vec<SigEntry> {
    let mut out = Vec::new();
    // Where the text before the next declaration starts: the end of the
    // last one rendered. Anything between (imports, skipped decls) is
    // stepped over by `head_start`.
    let mut prev_end = 0usize;
    for item in &program.items {
        let entry = match item {
            TopDecl::Fn(fd) if !internal(&fd.name.name) && fd.name.name != "main" => Some(SigEntry {
                kind: "fn",
                name: fd.name.name.clone(),
                signature: fn_head(src, prev_end, fd),
                members: Vec::new(),
                generated: Vec::new(),
            }),
            TopDecl::Locus(l) if !internal(&l.name.name) => Some(locus_entry(src, prev_end, l, shapes)),
            TopDecl::Type(t) if !internal(&t.name.name) => Some(type_entry(src, prev_end, t)),
            TopDecl::Topic(t) => Some(verbatim("topic", &t.name.name, src, prev_end, t.span)),
            TopDecl::Interface(i) => Some(verbatim("interface", &i.name.name, src, prev_end, i.span)),
            TopDecl::Const(c) if !internal(&c.name.name) => Some(const_entry(src, prev_end, c)),
            TopDecl::Unit(u) => Some(verbatim("unit", &u.name.name, src, prev_end, u.span)),
            TopDecl::Api(a) => Some(verbatim("api", &a.name.name, src, prev_end, a.span)),
            TopDecl::Constitution(c) => Some(constitution_entry(src, prev_end, c)),
            TopDecl::Group(g) => Some(verbatim("group", &g.name.name, src, prev_end, g.span)),
            _ => None,
        };
        if let Some(e) = entry {
            out.push(e);
            prev_end = item_end(item).unwrap_or(prev_end).max(prev_end);
        }
    }
    out
}

fn item_end(item: &TopDecl) -> Option<usize> {
    let span = match item {
        TopDecl::Fn(fd) => fd.span,
        TopDecl::Locus(l) => l.span,
        TopDecl::Type(t) => t.span,
        TopDecl::Topic(t) => t.span,
        TopDecl::Interface(i) => i.span,
        TopDecl::Const(c) => c.span,
        TopDecl::Unit(u) => u.span,
        TopDecl::Api(a) => a.span,
        TopDecl::Constitution(c) => c.span,
        TopDecl::Group(g) => g.span,
        _ => return None,
    };
    Some(span.end.as_usize())
}

/// A declaration rendered whole: its source text, comments out.
fn verbatim(kind: &'static str, name: &str, src: &str, prev_end: usize, span: hale_syntax::Span) -> SigEntry {
    SigEntry {
        kind,
        name: name.to_string(),
        signature: decl_text(src, prev_end, span.start.as_usize(), span.end.as_usize()),
        members: Vec::new(),
        generated: Vec::new(),
    }
}

/// `const N: T = v;` as written, the value cut when it is long: the
/// outline is for the type, and a table literal is not a signature.
fn const_entry(src: &str, prev_end: usize, c: &hale_syntax::ast::ConstDecl) -> SigEntry {
    let mut e = verbatim("const", &c.name.name, src, prev_end, c.span);
    if e.signature.len() > 100 {
        let head = e.signature.split(" = ").next().unwrap_or(&e.signature).to_string();
        e.signature = format!("{head} = …;");
    }
    e
}

/// `constitution C extends B { claim; claim; }`: the claims by name.
fn constitution_entry(src: &str, prev_end: usize, c: &ConstitutionDecl) -> SigEntry {
    let start = head_start(src, prev_end, c.span.start.as_usize());
    let mut head = collapse(&src[start..c.span.start.as_usize()]);
    head.push_str(&format!("constitution {}", c.name.name));
    if !c.extends.is_empty() {
        let bases: Vec<&str> = c.extends.iter().map(|b| b.name.as_str()).collect();
        head.push_str(&format!(" extends {}", bases.join(", ")));
    }
    let claims: Vec<String> = c.entries.iter().map(|e| format!("{};", e.name.name)).collect();
    SigEntry {
        kind: "constitution",
        name: c.name.name.clone(),
        signature: if claims.is_empty() { head } else { format!("{head} {{ {} }}", claims.join(" ")) },
        members: Vec::new(),
        generated: Vec::new(),
    }
}

/// A fn's head: its decorators through its return type, `fallible(E)`
/// and effects, ending where the body opens.
fn fn_head(src: &str, prev_end: usize, fd: &FnDecl) -> String {
    let start = fd.span.start.as_usize();
    let body = fd.body.span.start.as_usize();
    // An `@ffi` fn has no body; its synthesized block's span is not in
    // the source, so its head is the whole declaration.
    let end = if fd.ffi.is_none() && body > start && body <= fd.span.end.as_usize() {
        body
    } else {
        fd.span.end.as_usize()
    };
    let mut s = decl_text(src, prev_end, start, end);
    if !s.ends_with(';') {
        s.push(';');
    }
    s
}

fn type_entry(src: &str, prev_end: usize, t: &TypeDecl) -> SigEntry {
    let signature = decl_text(src, prev_end, t.span.start.as_usize(), t.span.end.as_usize());
    let mut generated = Vec::new();
    match &t.body {
        TypeDeclBody::Struct(fields) => {
            generated = presence_flags(fields);
        }
        TypeDeclBody::Enum(vs) if !vs.is_empty() && !vs.iter().all(|v| v.member) => {
            generated = enum_surface(&t.name.name, vs, !t.generics.is_empty());
        }
        _ => {}
    }
    SigEntry { kind: "type", name: t.name.name.clone(), signature, members: Vec::new(), generated }
}

/// The flags an `x?` field declares beside it (spec/types.md § Optional
/// fields): never in the source, always in the record.
fn presence_flags(fields: &[StructField]) -> Vec<String> {
    fields
        .iter()
        .filter(|f| !matches!(f.optional, FieldOptional::No | FieldOptional::Declared { .. }))
        .map(|f| format!("{}: Bool", f.name.name))
        .collect()
}

/// The four functions the compiler writes for an enum (spec/types.md), by
/// the enum pass's own rules: an op its `op_refusal` refuses (`parse` or
/// `variants` beside a variant that carries values, `variants` when the
/// only variant is the catch-all, any of the four on a generic enum) is
/// left out, and so is one whose word a variant declares, since that
/// spelling names the variant. `parse` never fails beside a catch-all.
fn enum_surface(name: &str, vs: &[EnumVariant], generic: bool) -> Vec<String> {
    use hale_syntax::enum_names::{op_refusal, Op, VariantShape};
    let shapes: Vec<VariantShape<'_>> = vs
        .iter()
        .map(|v| VariantShape { name: &v.name.name, fields: v.fields.len(), tag: v.tag.as_deref() })
        .collect();
    // the json codec's own reading of the tag's options
    let catch_all = vs.iter().any(hale_syntax::json_gen::variant_is_other);
    let lossless = vs.iter().filter(|v| !v.fields.is_empty()).count();
    [Op::Name, Op::Parse, Op::Variants, Op::Index]
        .into_iter()
        .filter(|op| !vs.iter().any(|v| v.name.name == op.word()))
        .filter(|op| op_refusal(name, &shapes, generic, *op).is_none())
        .map(|op| match op {
            Op::Name => format!("{name}::name(v) -> String"),
            Op::Parse if catch_all => format!("{name}::parse(s) -> {name}"),
            Op::Parse => format!("{name}::parse(s) -> {name} fallible(ParseError)"),
            // the lossless catch-all is left out: it needs a string
            Op::Variants => format!("{name}::variants: [{name}; {}]", vs.len() - lossless),
            Op::Index => format!("{name}::index(v) -> Int"),
        })
        .collect()
}

/// The methods a `@form` writes (spec/forms.md § Synthesized methods):
/// what each answers, `T` the cell, and the fallible ones marked.
pub(crate) fn form_surface(form: &str) -> Option<&'static [&'static str]> {
    Some(match form {
        "vec" => &[
            "push(x)",
            "get(i) -> T fallible(IndexError)",
            "set(i, x) fallible(IndexError)",
            "pop() -> T fallible(IndexError)",
            "len() -> Int",
            "is_empty() -> Bool",
            "sort()",
            "sort_by(cmp)",
            "sort_desc_by(cmp)",
            "clear()",
            "truncate(n)",
        ],
        "hashmap" => &[
            "get(key) -> T fallible(KeyError)",
            "set(value)",
            "has(key) -> Bool",
            "remove(key) fallible(KeyError)",
            "len() -> Int",
            "is_empty() -> Bool",
            "key_at(i) -> K fallible(IndexError)",
            "entry_at(i) -> T fallible(IndexError)",
            "bump(key)",
        ],
        "set" => &["insert(v)", "contains(k) -> Bool", "remove(k) fallible(KeyError)", "len() -> Int", "is_empty() -> Bool"],
        "ring_buffer" => &["push(x) -> Bool", "pop() -> T fallible(EmptyError)", "len() -> Int", "is_full() -> Bool"],
        "heap" => &[
            "push(x)",
            "pop() -> T fallible(EmptyError)",
            "peek() -> T fallible(EmptyError)",
            "len() -> Int",
            "is_empty() -> Bool",
            "clear()",
        ],
        "lru_cache" => &[
            "put(v)",
            "get(key) -> T fallible(KeyError)",
            "contains(key) -> Bool",
            "len() -> Int",
            "remove(key) -> T fallible(KeyError)",
        ],
        _ => return None,
    })
}

/// A `@form` locus's synthesized methods, less the ones its cell cannot
/// take: `sort()` on a vec of cells with no ordering, `bump(key)` on a
/// hashmap whose cell is more than its key and one counter (the checker's
/// `refuse_unordered_vec_sort` and `check_hashmap_bump`). A cell the seed
/// cannot resolve (a generic parameter, a type from outside) keeps the
/// method with its condition.
fn form_methods(l: &LocusDecl, shapes: &SeedShapes) -> Vec<String> {
    let Some(form) = l.form.as_ref().map(|f| f.name.name.as_str()) else {
        return Vec::new();
    };
    let Some(ops) = form_surface(form) else {
        return Vec::new();
    };
    let slot = l.members.iter().find_map(|m| match m {
        LocusMember::Capacity(cb) => cb.slots.first(),
        _ => None,
    });
    let cell = slot.map_or(Cell::Unknown, |s| shapes.resolve(&lsp::type_expr_str(&s.elem_ty)));
    let mut out = Vec::new();
    for op in ops {
        match (form, *op) {
            ("vec", "sort()") => match &cell {
                Cell::Known(_) => out.push(op.to_string()),
                Cell::Unknown => out.push("sort() (cells of Int, Float or String)".to_string()),
                Cell::Record(_) | Cell::Unordered => {}
            },
            ("hashmap", "bump(key)") => {
                let key = slot.and_then(|s| s.indexed_by.as_ref()).map(|k| k.name.as_str());
                match (&cell, key) {
                    (Cell::Record(fields), Some(key)) => {
                        let rest: Vec<&(String, String)> = fields.iter().filter(|(n, _)| n != key).collect();
                        if rest.len() == 1 && shapes.counts(&rest[0].1) {
                            out.push(op.to_string());
                        }
                    }
                    (Cell::Unknown, _) => out.push("bump(key) (a cell of the key and one Int)".to_string()),
                    _ => {}
                }
            }
            _ => out.push(op.to_string()),
        }
    }
    out
}

fn locus_entry(src: &str, prev_end: usize, l: &LocusDecl, shapes: &SeedShapes) -> SigEntry {
    let start = head_start(src, prev_end, l.span.start.as_usize());
    // The head runs to the body's `{`: decorators, `main`, generics and
    // header annotations as written.
    let open = open_brace(src, l.name.span.end.as_usize(), l.span.end.as_usize());
    let signature = collapse(&src[start..open]);
    let mut members = Vec::new();
    let mut prev = (open + 1).min(src.len());
    for m in &l.members {
        let (line, end) = match m {
            LocusMember::Params(pb) => {
                (Some(decl_text(src, prev, pb.span.start.as_usize(), pb.span.end.as_usize())), pb.span.end.as_usize())
            }
            LocusMember::Bus(b) => {
                (Some(decl_text(src, prev, b.span.start.as_usize(), b.span.end.as_usize())), b.span.end.as_usize())
            }
            LocusMember::Fn(fd) if !internal(&fd.name.name) => (Some(fn_head(src, prev, fd)), fd.span.end.as_usize()),
            LocusMember::Fn(fd) => (None, fd.span.end.as_usize()),
            LocusMember::Type(t) if !internal(&t.name.name) => {
                let e = type_entry(src, prev, t);
                let mut s = e.signature;
                if !e.generated.is_empty() {
                    s.push_str(&format!(" // generated: {}", e.generated.join(", ")));
                }
                (Some(s), t.span.end.as_usize())
            }
            LocusMember::Const(c) if !internal(&c.name.name) => (Some(const_entry(src, prev, c).signature), c.span.end.as_usize()),
            _ => (None, 0),
        };
        if let Some(s) = line {
            members.push(s);
        }
        prev = prev.max(end);
    }
    let generated = form_methods(l, shapes);
    SigEntry { kind: "locus", name: l.name.name.clone(), signature, members, generated }
}

/// The source text of a declaration from its leading decorators (which
/// may sit before `start`) to `end`, comments out and whitespace
/// collapsed.
fn decl_text(src: &str, prev_end: usize, start: usize, end: usize) -> String {
    let from = head_start(src, prev_end, start);
    let end = end.min(src.len()).max(from);
    collapse(&src[from..end])
}

/// Where the declaration whose keyword is at `start` begins: after the
/// last `;` or `}` at depth 0 between `prev_end` and `start` (the end of
/// an import or of a declaration not rendered), past whitespace and
/// comments. What remains is the decl's decorators and modifiers
/// (`@sealed`, `@form(vec)`, `main`), however many lines they take.
fn head_start(src: &str, prev_end: usize, start: usize) -> usize {
    let start = start.min(src.len());
    let prev_end = prev_end.min(start);
    let b = src.as_bytes();
    let mut boundary = prev_end;
    let mut depth: i32 = 0;
    let mut i = prev_end;
    while i < start {
        if let Some(e) = comment_end(b, i) {
            i = e.min(start);
            continue;
        }
        match b[i] {
            q @ (b'"' | b'`') => {
                i = skip_string(b, i, q).min(start);
                continue;
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' => depth = (depth - 1).max(0),
            b'}' => {
                depth -= 1;
                if depth <= 0 {
                    depth = 0;
                    boundary = i + 1;
                }
            }
            b';' if depth == 0 => boundary = i + 1,
            _ => {}
        }
        i += 1;
    }
    // Past whitespace and comments to the first token of the head.
    let mut i = boundary;
    while i < start {
        if b[i].is_ascii_whitespace() {
            i += 1;
        } else if let Some(e) = comment_end(b, i) {
            i = e.min(start);
        } else {
            break;
        }
    }
    i
}

/// When a comment starts at `i` (`//` to the line's end, `/* … */`,
/// which does not nest), the index just past it.
fn comment_end(b: &[u8], i: usize) -> Option<usize> {
    if b.get(i) != Some(&b'/') {
        return None;
    }
    match b.get(i + 1) {
        Some(b'/') => Some(b[i..].iter().position(|&c| c == b'\n').map_or(b.len(), |p| i + p)),
        Some(b'*') => Some(b[i + 2..].windows(2).position(|w| w == b"*/").map_or(b.len(), |p| i + 2 + p + 2)),
        _ => None,
    }
}

/// The index just past the string opened by the quote at `i`.
fn skip_string(b: &[u8], i: usize, q: u8) -> usize {
    let mut j = i + 1;
    while j < b.len() {
        if q == b'"' && b[j] == b'\\' {
            j += 2;
            continue;
        }
        if b[j] == q {
            return j + 1;
        }
        j += 1;
    }
    b.len()
}

/// The first `{` at depth 0 in `src[from..to]`, or `to`.
fn open_brace(src: &str, from: usize, to: usize) -> usize {
    let b = src.as_bytes();
    let to = to.min(b.len());
    let mut depth = 0i32;
    let mut i = from.min(to);
    while i < to {
        if let Some(e) = comment_end(b, i) {
            i = e;
            continue;
        }
        match b[i] {
            q @ (b'"' | b'`') => {
                i = skip_string(b, i, q);
                continue;
            }
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth -= 1,
            b'{' if depth <= 0 => return i,
            _ => {}
        }
        i += 1;
    }
    to
}

/// Source text on one line: comments (`///` docs included) out,
/// each run of whitespace one space, none inside parentheses' edges or
/// before a comma, no trailing comma, strings and tags kept as written.
fn collapse(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if let Some(e) = comment_end(b, i) {
            i = e;
            space = true;
            continue;
        }
        if c.is_ascii_whitespace() {
            space = true;
            i += 1;
            continue;
        }
        // A trailing comma before a closing brace is layout, not surface.
        if c == b'}' && out.ends_with(',') {
            out.pop();
            space = true;
        }
        let tight_after = out.ends_with('(') || out.ends_with('[') || out.is_empty();
        let tight_before = matches!(c, b')' | b']' | b',' | b';');
        if space && !tight_after && !tight_before {
            out.push(' ');
        }
        space = false;
        if c == b'"' || c == b'`' {
            let j = skip_string(b, i, c);
            out.push_str(&text[i..j]);
            i = j;
            continue;
        }
        // Nor one before a closing paren.
        if c == b')' && out.ends_with(',') {
            out.pop();
        }

        let ch = text[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::collapse;

    #[test]
    fn collapse_strips_comments_and_layout() {
        assert_eq!(
            collapse("fn f(\n    a: Int, // the a\n    /* old: c: Int, */\n    b: String = \"x  y\",\n) -> Int "),
            "fn f(a: Int, b: String = \"x  y\") -> Int"
        );
        assert_eq!(collapse("type E = enum {\n    A,\n    B,\n}"), "type E = enum { A, B }");
        assert_eq!(collapse("/// doc\ntype T {\n  k: String `json:\",omitempty\"`;\n}"), "type T { k: String `json:\",omitempty\"`; }");
    }
}
