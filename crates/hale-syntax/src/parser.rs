//! Recursive-descent parser for Hale.
//!
//! Produces an [`ast::Program`] from a token stream. Hand-written
//! per the team's choice (better diagnostic quality and direct
//! control over edge cases like mode-keywords-post-dot).
//!
//! Coverage: targets the v0 example ladder. Not all grammar
//! productions are implemented yet; missing ones produce a clear
//! "not yet implemented" error.

use crate::ast::*;
use crate::error::Diag;
use crate::lexer::{FStringPart, Token, TokenKind};
use crate::span::Span;

/// Parse a token stream into a Program. Source string is needed
/// for error rendering and for slicing literal text.
pub fn parse(tokens: Vec<Token>, source: &str) -> Result<Program, Vec<Diag>> {
    parse_in(tokens, source, &mut EffectClasses::default())
}

/// [`parse`], interning user effect classes into `classes` — the load's
/// one table, shared by every seed it parses — and leaving it as this
/// parse left it, whether or not the parse succeeded.
pub fn parse_in(
    tokens: Vec<Token>,
    source: &str,
    classes: &mut EffectClasses,
) -> Result<Program, Vec<Diag>> {
    let mut p = Parser::new(tokens);
    p.effect_names = std::mem::take(&mut classes.names);
    p.declared_effects = std::mem::take(&mut classes.declared);
    p.effect_defs = std::mem::take(&mut classes.defs);
    let prog = p.parse_program();
    classes.names = std::mem::take(&mut p.effect_names);
    classes.declared = std::mem::take(&mut p.declared_effects);
    classes.defs = std::mem::take(&mut p.effect_defs);
    match prog {
        Ok(mut prog) if p.diags.is_empty() => {
            // GH #1674: each `///` doc comment to the declaration it
            // precedes, the rest recorded for the checker to warn at
            let (found, stray) = crate::docs::scan(source, &p.tokens);
            crate::docs::attach(&mut prog, &p.tokens, found, stray);
            // #353 cluster B: rewrite recognized element chains into
            // ordinary loops here, so typecheck and codegen both see a
            // `while` and neither needs to learn about chains.
            crate::chains::desugar_chains(&mut prog);
            Ok(prog)
        }
        Ok(_) => Err(std::mem::take(&mut p.diags)),
        Err(d) => {
            p.diags.push(d);
            Err(std::mem::take(&mut p.diags))
        }
    }
}

/// GH #1490: the refusal of `@bounded_by(<name>)` beside `@unbounded` on
/// one fn or hook (`what`: "this hook", "`f`"). The parser says it of a
/// hook, the check of a fn; the sentence is one.
pub fn bounded_by_with_unbounded(what: &str) -> String {
    format!(
        "`@unbounded` and `@bounded_by(...)` on {what}: both silence the \
         same warnings, and they say opposite things about the growth. Keep \
         `@bounded_by(<name>)` when you know the input that bounds it, \
         `@unbounded` while it is not yet understood."
    )
}

/// GH #723: the fn-level contract decorators collected from one run.
///
/// `@unbounded` (the memory-bound advisory carve-out), `@hot` (hot-path
/// certification), `@budget(...)` (quantitative ceilings) and the
/// effect assertions (`@no_*` sugar and the general `@effects(...)`)
/// state orthogonal things, so the parser accepts whatever is written
/// in whatever order and merges it onto the fn. Whether the resulting
/// STACK makes sense is a check-time question (see
/// `FnDecl::decorators`), so nothing here rejects a combination.
#[derive(Default)]
struct FnDecorators {
    unbounded: bool,
    /// GH #1490: `@bounded_by(<name>)` — the first one written; a second
    /// is kept in `written` for the check's duplicate rule.
    bounded_by: Option<String>,
    hot: bool,
    budget: Option<u32>,
    /// GH #1417: `@rpc` / `@rpc(requires: [R, …])`.
    rpc: Option<RpcAttr>,
    /// GH #2134: `@vectorize` / `@vectorize(min_width: N)`, the first one
    /// written; a second is kept in `written` for the duplicate rule.
    vectorize: Option<VectorizeAttr>,
    quantities: Vec<(QuantDim, u64)>,
    effects: Vec<EffectAssert>,
    /// Every decorator as written, in source order — the record the
    /// coherence check points at.
    written: Vec<FnDecorator>,
    /// The decorators' merged span, folded into the fn's span so the
    /// declaration still starts at its first `@`.
    span: Option<Span>,
}

impl FnDecorators {
    fn note(&mut self, name: &str, span: Span) {
        self.written.push(FnDecorator {
            name: name.to_string(),
            span,
        });
        self.span = Some(match self.span {
            Some(prev) => prev.merge(span),
            None => span,
        });
    }

    /// True when nothing that constrains a fn was written. An
    /// `@effects(depends: {…})` is exactly this case: a locus-level
    /// clause spelled with the fn decorators' syntax.
    fn is_contract_free(&self) -> bool {
        !self.unbounded
            && self.bounded_by.is_none()
            && !self.hot
            && self.budget.is_none()
            && self.quantities.is_empty()
            && self.effects.is_empty()
    }

    /// The decorators as written, for a diagnostic: "`@unbounded`,
    /// `@no_syscall`".
    fn written_list(&self) -> String {
        self.written
            .iter()
            .map(|d| format!("`@{}`", d.name))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Stamp the run onto the fn it precedes.
    fn apply_to_fn(self, fn_decl: &mut FnDecl) {
        if self.unbounded {
            fn_decl.unbounded = true;
        }
        if self.bounded_by.is_some() {
            fn_decl.bounded_by = self.bounded_by;
        }
        if self.hot {
            fn_decl.hot = true;
        }
        if self.budget.is_some() {
            fn_decl.budget = self.budget;
        }
        if self.rpc.is_some() {
            fn_decl.rpc = self.rpc;
        }
        if self.vectorize.is_some() {
            fn_decl.vectorize = self.vectorize;
        }
        fn_decl.quantities.extend(self.quantities);
        fn_decl.effects.extend(self.effects);
        fn_decl.decorators = self.written;
        if let Some(s) = self.span {
            fn_decl.span = s.merge(fn_decl.span);
        }
    }
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    diags: Vec<Diag>,
    /// #345: intern table for user effect-class names, and the subset
    /// that an `effect NAME;` declaration actually introduced. An
    /// unrecognised name in `@effects(...)` is interned here and
    /// rejected later if it was never declared — erroring at parse
    /// would make `effect money;` unusable, and accepting silently
    /// would turn a typo into a contract that passes.
    effect_names: Vec<String>,
    declared_effects: Vec<u16>,
    /// #354: parallel to `effect_names`; `Some` for a class declared
    /// as a union of others.
    effect_defs: Vec<Option<Vec<EffectClass>>>,
    /// #382 phase 3: `domain wing = { delta, gamma };` — closed
    /// index domains for effect families. Parser-local (no AST
    /// item, like `effect`): a family instantiates against a domain
    /// declared EARLIER IN THE SAME FILE, which is what lets the
    /// parser expand every instantiation eagerly and keep the whole
    /// reduction inside the existing class machinery.
    domains: Vec<(String, Vec<String>)>,
    /// v1.x-FORM-1: tracks whether we're inside the body of a
    /// fallible fn. When true, leading-statement `fail` Ident is
    /// recognized as the fail-keyword. Outside that context,
    /// `fail` lexes and parses as an ordinary identifier (so
    /// `let fail = 0;` outside a fallible body stays admissible).
    in_fallible_body: bool,
    /// F.69 (GH #2223): the group declarations this parse synthesized
    /// for differences written inline in claim operands
    /// (`forbid reaches(program except { cli }, …)`), appended to the
    /// program's items when the parse ends. One per distinct spelling.
    synth_groups: Vec<GroupDecl>,
    /// GH #725: reserved words this parse has already reported as a
    /// name. A word written where a name belongs is ONE authoring
    /// mistake, but it is read back at every use site (`self.epoch`,
    /// a call to the misnamed fn, the loop that reads the local), so
    /// repeating the diagnostic per occurrence buries the one line
    /// that says what to rename. The first occurrence — the
    /// declaration, in ordinary source order — is reported; later
    /// occurrences of the SAME word recover silently.
    reserved_as_name: Vec<&'static str>,
    /// GH #863: built-in call forms ([`BUILTIN_CALL_FORMS`]) this
    /// parse has already reported as a free `fn` name. Same ledger
    /// idea as `reserved_as_name`, one layer out: the mistake is the
    /// declaration, so once it is reported the call sites stop being
    /// claimed by the builtin and parse as ordinary calls. Without
    /// that, `fn sum(...)` followed by `sum(a, b)` reported the
    /// declaration AND `expected ), got Comma` at the call — two
    /// messages for one rename.
    builtin_named_as_fn: Vec<&'static str>,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Parser {
            tokens,
            pos: 0,
            diags: Vec::new(),
            effect_names: Vec::new(),
            declared_effects: Vec::new(),
            effect_defs: Vec::new(),
            domains: Vec::new(),
            in_fallible_body: false,
            synth_groups: Vec::new(),
            reserved_as_name: Vec::new(),
            builtin_named_as_fn: Vec::new(),
        }
    }

    /// #382 phase 3: optional `(index)` suffix on an effect-class
    /// name — `knowledge(delta)` / `knowledge(*)`. The
    /// instantiation interns as an ordinary class whose NAME is the
    /// full spelling, so everything downstream (masks, complements,
    /// remap, did-you-mean) works unchanged. Returns the full name.
    fn finish_class_name(&mut self, base: String) -> Result<String, Diag> {
        if !matches!(self.peek(), TokenKind::LParen) {
            return Ok(base);
        }
        self.bump(); // `(`
        let arg_tok = self.peek_token().clone();
        let arg = match &arg_tok.kind {
            TokenKind::Ident(s) => {
                let s = s.clone();
                self.bump();
                s
            }
            TokenKind::Star => {
                self.bump();
                "*".to_string()
            }
            other => {
                return Err(Diag::parse(
                    arg_tok.span,
                    format!(
                        "expected an index name or `*` inside `{}(...)`, \
                         got {:?}",
                        base, other
                    ),
                ));
            }
        };
        self.expect(TokenKind::RParen, ")")?;
        Ok(format!("{}({})", base, arg))
    }

    // === helpers ==========================================

    fn peek(&self) -> &TokenKind {
        &self.tokens[self.pos].kind
    }

    fn peek_token(&self) -> &Token {
        &self.tokens[self.pos]
    }

    fn peek_at(&self, n: usize) -> &TokenKind {
        let i = self.pos + n;
        if i < self.tokens.len() {
            &self.tokens[i].kind
        } else {
            &TokenKind::Eof
        }
    }

    fn bump(&mut self) -> Token {
        let t = self.tokens[self.pos].clone();
        if !matches!(t.kind, TokenKind::Eof) {
            self.pos += 1;
        }
        t
    }

    /// Token-shape test. Compares only the token's *discriminant*,
    /// so a payload-carrying kind (`Ident`, `StringLit`, `IntLit`,
    /// …) matches ANY token of that kind regardless of its payload
    /// — `at(&TokenKind::Ident("enum".into()))` is true for every
    /// identifier. A contextual keyword must therefore be matched
    /// on its spelling (`matches!(self.peek(), TokenKind::Ident(s)
    /// if s == "enum")`), never through `at` / `eat` / `expect`.
    /// GH #759 was exactly that mistake.
    fn at(&self, kind: &TokenKind) -> bool {
        std::mem::discriminant(self.peek()) == std::mem::discriminant(kind)
    }

    /// Consume the next token if it has `kind`'s shape. Same
    /// discriminant-only caveat as [`Parser::at`].
    fn eat(&mut self, kind: &TokenKind) -> bool {
        if self.at(kind) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, kind: TokenKind, what: &str) -> Result<Token, Diag> {
        if std::mem::discriminant(self.peek()) == std::mem::discriminant(&kind) {
            Ok(self.bump())
        } else {
            let span = self.peek_token().span;
            Err(Diag::parse(
                span,
                format!("expected {}, got {:?}", what, self.peek()),
            ))
        }
    }

    /// Is the next token the contextual keyword `w`? Contextual
    /// keywords lex as `Ident`, so they are matched on spelling (see
    /// the caveat on [`Parser::at`]).
    fn at_word(&self, w: &str) -> bool {
        matches!(self.peek(), TokenKind::Ident(s) if s == w)
    }

    /// F.52 (GH #1951 item 3): `name?` outside a `type`'s field list. Only
    /// a record field is optional; `what` names the position refused.
    fn refuse_optional_mark(&self, name: &Ident, what: &str) -> Result<(), Diag> {
        if !self.at(&TokenKind::Question) {
            return Ok(());
        }
        Err(Diag::parse(
            self.peek_token().span,
            format!(
                "`{}?`: {what} is never optional. Only a field of a `type` takes `?` (`x?: T`, \
                 with its presence flag `has_x`); absence in a computation is `fallible(E)` \
                 (spec/decisions.md F.52)",
                name.name
            ),
        ))
    }

    /// Consume the contextual keyword `w` if it is next.
    fn eat_word(&mut self, w: &str) -> bool {
        if self.at_word(w) {
            self.bump();
            true
        } else {
            false
        }
    }

    /// Expect the contextual keyword `w`.
    fn expect_word(&mut self, w: &str) -> Result<Token, Diag> {
        if self.at_word(w) {
            Ok(self.bump())
        } else {
            let span = self.peek_token().span;
            Err(Diag::parse(
                span,
                format!("expected `{}`, got {:?}", w, self.peek()),
            ))
        }
    }

    /// m66: close a generic-args list. Accepts `>` directly, OR
    /// splits a `>>` token in-place (consumes one `>`, rewrites
    /// the current token to a single `>` so the enclosing parser
    /// frame can close the next generic args list with the second
    /// `>`). This lifts the parser-only nested-generics ambiguity
    /// `Box<Box<Int>>` without changing the lexer (which still
    /// emits `Shr` for `>>` because shift-right needs it in
    /// expression position). Returns a Token whose span is the
    /// first half of the `>>` byte range when split.
    fn expect_gt_or_split_shr(&mut self) -> Result<Token, Diag> {
        if matches!(self.peek(), TokenKind::Gt) {
            return Ok(self.bump());
        }
        if matches!(self.peek(), TokenKind::Shr) {
            let span = self.peek_token().span;
            let start = span.start.0 as usize;
            let end = span.end.0 as usize;
            let mid = start + 1;
            // Synthesize the inner closer's `>` token (first half
            // of `>>`) and rewrite the current slot to the outer
            // closer's `>` (second half).
            let first_gt = Token::new(
                TokenKind::Gt,
                crate::span::Span::new(start, mid),
            );
            self.tokens[self.pos] = Token::new(
                TokenKind::Gt,
                crate::span::Span::new(mid, end),
            );
            return Ok(first_gt);
        }
        let span = self.peek_token().span;
        Err(Diag::parse(
            span,
            format!("expected `>`, got {:?}", self.peek()),
        ))
    }

    /// GH #725: the one diagnostic for a reserved word written where
    /// a name belongs. It names the word, the declaration context it
    /// was written in, and where it is — `spec/tokens.md` § Reserved
    /// words is the canonical list, and Hale has no escaped-identifier
    /// form, so renaming is the only fix.
    ///
    /// Returns `true` the first time a given word is reported and
    /// `false` afterwards, so a caller can tell "reported here" from
    /// "already said, recover quietly" (see `reserved_as_name`).
    fn reserved_word_as_name(
        &mut self,
        kw: &'static str,
        span: Span,
        what: &str,
    ) -> bool {
        if self.reserved_as_name.contains(&kw) {
            return false;
        }
        self.reserved_as_name.push(kw);
        self.diags
            .push(Diag::parse(span, reserved_name_message(kw, what)));
        true
    }

    /// GH #863 / GH #880: a free `fn` may not take the name of a
    /// built-in call form ([`BUILTIN_CALL_FORMS`]). `sum` / `prod`
    /// are claimed by this parser at expression head; `min`, `max`,
    /// `abs`, `to_string`, `Int`, `Float`, `len`, `starts_with` and
    /// `contains` by codegen arms that match the callee name ahead
    /// of `user_fns`; `check_closures` by the statement-position
    /// dispatch. Either way the declaration could never be reached,
    /// so the old behavior was a check/build divergence (`hale
    /// check` ok, `hale build` "unsupported in codegen v0",
    /// unlocated) or — for `abs`, `to_string`, `Int`, `Float` and a
    /// two-arg `min` / `max` — a silently hijacked call that ran the
    /// builtin and never the body.
    ///
    /// The four printers invert it: `user_fns` is consulted first,
    /// so the declaration captures every `print(...)` in the program
    /// AND in the merged Hale-source stdlib, which is why `fn
    /// print(a: Int)` made an unrelated `println("hi")` unbuildable.
    ///
    /// Reported at the NAME, in the `reserved_word_as_name` shape,
    /// and recorded so the call sites recover as ordinary calls.
    /// Locus methods and interface methods are NOT affected: they are
    /// reached through a receiver (`self.sum()`), which no builtin claims — `free` is false for
    /// those call sites.
    fn reject_builtin_call_form_as_fn(&mut self, name: &Ident) {
        let Some((word, why)) = builtin_call_form(&name.name) else {
            return;
        };
        if self.builtin_named_as_fn.contains(&word) {
            return;
        }
        self.builtin_named_as_fn.push(word);
        let why = match why {
            Some(w) => w.to_string(),
            None => format!(
                "every `{}(...)` call site lowers to the builtin",
                word
            ),
        };
        self.diags.push(Diag::parse(
            name.span,
            format!(
                "`{w}` is a built-in call form and cannot name a fn; \
                 rename it ({why}, so the declaration could never be \
                 reached — spec/tokens.md § Built-in identifiers \
                 lists them). A locus METHOD may still be named \
                 `{w}`: it is reached through a receiver, which no \
                 builtin claims.",
                w = word,
                why = why,
            ),
        ));
    }

    /// A locus METHOD named like a lifecycle hook or the failure
    /// handler: that name IS the hook (`run() { … }` declares `run`), so
    /// a `fn` of the name would
    /// collide with it. The words are contextual keywords — a field,
    /// parameter, local or free fn may take them — and this is the one
    /// declaration position that stays refused.
    fn reject_hook_name_as_method(&mut self, name: &Ident) {
        let word = name.name.as_str();
        let what = if is_lifecycle_word(word) {
            format!(
                "the `{word}` lifecycle hook — declare the hook as \
                 `{word}() {{ … }}` (no `fn`)"
            )
        } else if word == "on_failure" {
            "the failure handler — declare it as `on_failure(c: Child) \
             { … }` (no `fn`)"
                .to_string()
        } else {
            return;
        };
        self.diags.push(Diag::parse(
            name.span,
            format!(
                "a locus method cannot be named `{word}`: that name is \
                 {what}, or rename the method. (`{word}` is a contextual \
                 keyword, so a field, parameter, local or free fn may use \
                 it — spec/tokens.md § Reserved words.)"
            ),
        ));
    }

    /// GH friction sweep 2026-10-12: a free `fn` may not take a
    /// recovery word (`restart`, `bubble`, ...). The words are
    /// contextual, but `restart(x);` at statement head IS the recovery
    /// statement, so a call to such a fn could not be written as a
    /// statement — the declaration would be half-reachable. A locus
    /// method of the name is reached through a receiver
    /// (`self.restart()`), which no statement claims, and stays legal.
    fn reject_recovery_word_as_free_fn(&mut self, name: &Ident) {
        if RecoveryOp::from_word(&name.name).is_none() {
            return;
        }
        self.diags.push(Diag::parse(
            name.span,
            format!(
                "`{w}` cannot name a free fn: `{w}(…);` at statement head \
                 is the `{w}` recovery statement, so a call to the fn could \
                 not be written as a statement; rename it. A field, \
                 parameter, local or locus method may still be named \
                 `{w}` (spec/tokens.md § Recovery primitives).",
                w = name.name
            ),
        ));
    }

    /// Reserved-word recovery for a DECLARATION name (GH #725):
    /// record the one located diagnostic, then carry on with the
    /// keyword's own spelling as the name so the rest of the
    /// declaration — and the rest of the file — still parses. The
    /// recovered tree is never handed back ([`parse`] fails whenever
    /// `diags` is non-empty), so this buys diagnostic locality only:
    /// the author sees the reserved word where they wrote it instead
    /// of the wreckage the abandoned declaration causes downstream.
    fn expect_decl_name(&mut self, what: &str) -> Result<Ident, Diag> {
        if let Some(kw) = self.peek().keyword_lexeme() {
            let span = self.peek_token().span;
            self.reserved_word_as_name(kw, span, what);
            self.bump();
            return Ok(Ident::new(kw, span));
        }
        self.expect_ident(what)
    }

    /// GH #2229: a constitution an `extends` or an `adopt` names — a
    /// bare name (one this seed or an import declares), or the stdlib's
    /// by its path (`std::law::Standard`), as `--adopt` and an
    /// environment name it. The path is one name, its segments joined by
    /// `::`, spanning them all. Another seed's constitution is named bare
    /// across the import, so a path that is not the stdlib's is refused.
    fn expect_constitution_ref(&mut self, what: &str) -> Result<Ident, Diag> {
        let first = self.expect_ident(what)?;
        if !matches!(self.peek(), TokenKind::ColonColon) {
            return Ok(first);
        }
        let mut name = first.name.clone();
        let mut span = first.span;
        while matches!(self.peek(), TokenKind::ColonColon) {
            self.bump();
            let seg = self.expect_ident(what)?;
            name.push_str("::");
            name.push_str(&seg.name);
            span = span.merge(seg.span);
        }
        if first.name != "std" {
            return Err(Diag::parse(
                span,
                format!(
                    "`{name}`: a constitution another seed declares is named bare across the import \
                     (`{}`), and only the stdlib's takes its path (`std::law::Standard`)",
                    name.rsplit("::").next().unwrap_or(&name)
                ),
            ));
        }
        Ok(Ident::new(name, span))
    }

    fn expect_ident(&mut self, what: &str) -> Result<Ident, Diag> {
        match self.peek().clone() {
            TokenKind::Ident(name) => {
                let span = self.peek_token().span;
                self.bump();
                Ok(Ident::new(name, span))
            }
            other => {
                let span = self.peek_token().span;
                if let Some(kw) = other.keyword_lexeme() {
                    // GH #725: the same sentence the recovering path
                    // (`expect_decl_name`) emits — a position that
                    // cannot resynchronize still says what to rename.
                    self.reserved_as_name.push(kw);
                    return Err(Diag::parse(
                        span,
                        reserved_name_message(kw, what),
                    ));
                }
                Err(Diag::parse(
                    span,
                    format!("expected {}, got {:?}", what, other),
                ))
            }
        }
    }

    /// Like [`expect_ident`] but also accepts mode keywords as
    /// member names (per F.10) plus framework keywords that
    /// conflict with field names of built-in struct values
    /// (notably `closure` on a `ClosureViolation` value). The
    /// post-`.` position is unambiguous, so admitting reserved
    /// words here is always safe.
    ///
    /// `what` names the position for the diagnostic — a struct-decl
    /// body declares "a field", a post-`.` access reads "a field or
    /// method". A reserved word that `try_member_keyword_as_name`
    /// does NOT admit (e.g. `match`, `return`) gets the GH #725
    /// reserved-word sentence and recovers with the keyword's own
    /// spelling, so the surrounding `type` body or expression keeps
    /// parsing and the author sees one error at the word they wrote.
    fn expect_member_name(&mut self, what: &str) -> Result<Ident, Diag> {
        if let Some(name) = try_member_keyword_as_name(self.peek()) {
            let span = self.peek_token().span;
            self.bump();
            return Ok(Ident::new(name, span));
        }
        match self.peek().clone() {
            TokenKind::Ident(name) => {
                let span = self.peek_token().span;
                self.bump();
                Ok(Ident::new(name, span))
            }
            other => {
                let span = self.peek_token().span;
                if let Some(kw) = other.keyword_lexeme() {
                    self.reserved_word_as_name(kw, span, what);
                    self.bump();
                    return Ok(Ident::new(kw, span));
                }
                Err(Diag::parse(
                    span,
                    format!("expected {}, got {:?}", what, other),
                ))
            }
        }
    }

    /// A declaration reference that may be QUALIFIED by an import
    /// alias — a role named in `requires: [lib::reader]` or a role's
    /// `includes`. The position keeps its `Ident` shape with the path
    /// joined by `::`, exactly as a `bindings { }` entry's
    /// imported topic does (GH #527 B6); the cross-seed rename pass
    /// collapses the joined name to the mangled decl before
    /// typecheck, so the checker and codegen both see the one name
    /// the imported declaration ends up at.
    fn expect_qualified_ident(&mut self, what: &str) -> Result<Ident, Diag> {
        let mut name = self.expect_ident(what)?;
        while matches!(self.peek(), TokenKind::ColonColon) {
            self.bump();
            let seg = self.expect_ident(what)?;
            name = Ident::new(format!("{}::{}", name.name, seg.name), name.span.merge(seg.span));
        }
        Ok(name)
    }

    // === top level ========================================

    fn parse_program(&mut self) -> Result<Program, Diag> {
        let start = self.peek_token().span.start;
        let mut imports = Vec::new();
        let mut items = Vec::new();

        // Imports may appear at the start.
        while self.at(&TokenKind::Import) {
            imports.push(self.parse_import()?);
        }

        while !matches!(self.peek(), TokenKind::Eof) {
            // Tolerate stray semicolons (defensive).
            if self.eat(&TokenKind::Semi) {
                continue;
            }
            // An `import` keyword here means imports were mis-ordered:
            // the grammar (spec/grammar.ebnf) requires every import to
            // precede every top-level decl. Emit a typed error and
            // consume the bad import so the parser can recover instead
            // of looping on the same token (recover_to_top_level used
            // to list `Import` as a stop token and never advanced past
            // it — that produced an unbounded-allocation infinite loop
            // surfaced as a multi-GB OOM on real source).
            if matches!(self.peek(), TokenKind::Import) {
                let span = self.peek_token().span;
                self.diags.push(Diag::parse(
                    span,
                    "`import` statements must appear before any top-level \
                     declaration (per spec/grammar.ebnf `program = \
                     { import_decl } , { top_decl }`); move this import \
                     to the top of the file."
                        .to_string(),
                ));
                // Consume the offending `import "..." [as <ident>];`
                // shape so parsing makes forward progress.
                let _ = self.parse_import();
                continue;
            }
            // F.57: `module NAME { … }` was removed. A program that still
            // writes one gets one error at the word, and the braces are
            // skipped whole so nothing inside them reports again.
            if self.at_removed_module_decl() {
                let span = self.peek_token().span;
                self.diags.push(Diag::parse(span, REMOVED_MODULE_DECL.to_string()));
                self.bump(); // `module`
                self.bump(); // its name
                self.skip_balanced_braces();
                continue;
            }
            match self.parse_top_decl() {
                Ok(item) => items.push(item),
                Err(d) => {
                    self.diags.push(d);
                    self.recover_to_top_level();
                }
            }
        }

        // F.69 (GH #2223): the differences claim operands wrote inline
        // become group declarations of this program, after the authored
        // items so their spans never reorder anything an author wrote.
        for g in std::mem::take(&mut self.synth_groups) {
            items.push(TopDecl::Group(g));
        }

        let end = self.peek_token().span.end;
        Ok(Program {
            // the table as this parse leaves it; the parser keeps it for
            // the load's next seed (`parse_in`)
            effect_names: self.effect_names.clone(),
            declared_effects: self.declared_effects.clone(),
            effect_defs: self.effect_defs.clone(),
            imports,
            items,
            span: Span {
                start,
                end,
            },
            stray_docs: Vec::new(),
        })
    }

    /// F.57: the removed `module NAME {` form, told from an identifier
    /// named `module` by the name and the `{` that follow it.
    fn at_removed_module_decl(&self) -> bool {
        matches!(self.peek(), TokenKind::Ident(s) if s == "module")
            && matches!(self.peek_at(1), TokenKind::Ident(_))
            && matches!(self.peek_at(2), TokenKind::LBrace)
    }

    /// Consume a `{ … }` group, nested braces included, from its `{` to
    /// its matching `}` (or to the end of the file when it never closes).
    fn skip_balanced_braces(&mut self) {
        let mut depth = 0usize;
        loop {
            match self.peek() {
                TokenKind::Eof => return,
                TokenKind::LBrace => depth += 1,
                TokenKind::RBrace => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        self.bump();
                        return;
                    }
                }
                _ => {}
            }
            self.bump();
        }
    }

    fn recover_to_top_level(&mut self) {
        // Skip until we find a likely top-level start. `Import` is
        // intentionally NOT in this set: imports are only valid at
        // the top of the file, so an `import` keyword encountered
        // during recovery is itself a mis-ordering error, not a
        // valid resume point. Including it caused an infinite-loop
        // OOM when a parse error landed in front of a mis-ordered
        // import (the second `parse_program` loop kept failing on
        // the same import token and recovery kept stopping at it).
        // The mis-ordered case is now caught explicitly in
        // `parse_program`.
        // GH #2229: `main locus` resumes at `main`. Resuming at `locus`
        // read `main locus App { … claims { … } }` as a plain locus, and
        // its `claims` block as one in a locus that is not `main`, an
        // error the author never made. Only past where recovery began,
        // so a failure at that `main` itself still moves on.
        let start = self.pos;
        while !matches!(
            self.peek(),
            TokenKind::Eof
                | TokenKind::Locus
                | TokenKind::Type
                | TokenKind::Const
                | TokenKind::Fn
        ) && !self.at_removed_module_decl()
            && !(self.pos > start
                && matches!(self.peek(), TokenKind::Ident(s) if s == "main")
                && matches!(self.peek_at(1), TokenKind::Locus))
        {
            self.bump();
        }
    }

    fn parse_import(&mut self) -> Result<Import, Diag> {
        let kw = self.expect(TokenKind::Import, "import")?;
        // GH #860: the literal's own span travels with the path —
        // an unresolvable import is reported under the string, not
        // under the whole statement.
        let (path, path_span) = match self.peek().clone() {
            TokenKind::StringLit(s) => {
                let span = self.peek_token().span;
                self.bump();
                (s, span)
            }
            other => {
                return Err(Diag::parse(
                    self.peek_token().span,
                    format!("expected import path string, got {:?}", other),
                ));
            }
        };
        // v1.x-IMPORT: the `as <alias>` clause is required. The
        // alias names the namespace at the import site so every
        // cross-seed reference reads as `alias::Name` — the same
        // forcing-function discipline as v1.x-3's no-default-sub-
        // mode rule and v1.x-FORM-2's two-channel rule.
        if !self.peek_is_kw_as() {
            return Err(Diag::parse(
                self.peek_token().span,
                format!(
                    "import \"{}\" must declare an alias: `import \"{}\" as <name>;` \
                     (v1.x-IMPORT requires the namespace to be named at the import site)",
                    path, path,
                ),
            ));
        }
        self.bump();
        let alias = self.expect_ident("import alias")?.name;
        // GH #1951 item 6: an optional import list, `{ Name, Other as
        // Mine }` — each listed name bare in this seed, and re-exported
        // through its alias (F.51). No globs: every name is spelled.
        let mut items: Vec<ImportItem> = Vec::new();
        if matches!(self.peek(), TokenKind::LBrace) {
            self.bump();
            loop {
                if matches!(self.peek(), TokenKind::RBrace) {
                    if items.is_empty() {
                        return Err(Diag::parse(
                            self.peek_token().span,
                            format!(
                                "the import list of \"{}\" names nothing: list the names to bring in bare \
                                 (`{{ Name, Other as Mine }}`), or drop the braces",
                                path,
                            ),
                        ));
                    }
                    break;
                }
                if matches!(self.peek(), TokenKind::Star) {
                    return Err(Diag::parse(
                        self.peek_token().span,
                        "an import list names each name it brings in; there is no glob \
                         (`import \"...\" as a { Name, Other };`)"
                            .to_string(),
                    ));
                }
                let name = self.expect_ident("a name in the import list")?;
                let rename = if self.peek_is_kw_as() {
                    self.bump();
                    Some(self.expect_ident("the name after `as` in the import list")?)
                } else {
                    None
                };
                let end = rename.as_ref().map_or(name.span, |r| r.span);
                items.push(ImportItem { span: name.span.merge(end), name, rename });
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(TokenKind::RBrace, "}")?;
        }
        let semi = self.expect(TokenKind::Semi, ";")?;
        Ok(Import {
            path,
            alias: Some(alias),
            span: kw.span.merge(semi.span),
            path_span,
            items,
        })
    }

    fn parse_top_decl(&mut self) -> Result<TopDecl, Diag> {
        // Annotation prefix dispatch. `@form(...)` and
        // `@locality(...)` precede `locus` (and may stack on
        // one another); `@ffi("c")` precedes `fn`. Peek the
        // ident after `@` to decide which annotation parser to
        // call. After consuming all leading annotations the
        // remaining token is either `Locus` / `Ident("main")`
        // (for `main locus`) — locus path — or `Fn` (for `@ffi`).
        let mut form: Option<FormAnnotation> = None;
        let mut locality: Option<LocalityAnnotation> = None;
        let mut export_locus = false;
        let mut bounded_locus = false;
        let mut phase_effects: Option<PhaseEffects> = None;
        // RFC #330
        let mut depends: Option<DependsSet> = None;
        let mut supervised_locus = false;
        // GH #436: `@sealed locus` — params readable only from inside.
        let mut sealed_locus = false;
        // GH #1530: `@repo(T) locus …` — the locus is the place T's state lives.
        let mut repo_locus: Option<RepoAnnotation> = None;
        let mut runs_under: Option<Ident> = None;
        let mut leading_span: Option<Span> = None;
        loop {
            if !matches!(self.peek(), TokenKind::At) {
                break;
            }
            let kind_tok = self.peek_at(1);
            // RFC #2035 (F.54): `@display("...") type T { ... }` declares how
            // a record renders as text. An enum's templates are per variant
            // (`@display("buy") Buy`), parsed with the variant. It stacks
            // over `@positional`.
            if matches!(&kind_tok, TokenKind::Ident(s) if s == "display") {
                let at = self.expect(TokenKind::At, "@")?;
                self.bump(); // `display`
                if leading_span.is_some() || form.is_some() || locality.is_some() {
                    return Err(Diag::parse(at.span, "`@display` marks a record `type`, and a locus takes none"));
                }
                let tpl = self.parse_display_args(at.span)?;
                if matches!(self.peek(), TokenKind::Locus)
                    || matches!(self.peek(), TokenKind::Ident(s) if s == "main")
                {
                    return Err(Diag::parse(
                        tpl.span,
                        "a locus takes no `@display`: a locus is never printable (spec/semantics.md § Rendering values \
                         as text), so it has no text form to declare",
                    ));
                }
                let decl = if matches!(self.peek(), TokenKind::At) {
                    self.parse_top_decl()?
                } else if matches!(self.peek(), TokenKind::Type) {
                    TopDecl::Type(self.parse_type_decl()?)
                } else {
                    return Err(Diag::parse(
                        self.peek_token().span,
                        "expected `type` after `@display(\"...\")`: it marks a record (`@display(\"{x}, {y}\") type \
                         Point { ... }`), and an enum's variants take one each (`@display(\"buy\") Buy`)",
                    ));
                };
                let TopDecl::Type(mut td) = decl else {
                    return Err(Diag::parse(tpl.span, "`@display` marks a record `type`; a locus or a fn takes none"));
                };
                let refusal = match &td.body {
                    TypeDeclBody::Struct(fields) => {
                        if !td.generics.is_empty() {
                            Some(format!(
                                "`{}` is generic, and a generic record takes no `@display` yet: its holes' types \
                                 differ per argument",
                                td.name.name
                            ))
                        } else {
                            let names: Vec<&str> = fields.iter().map(|f| f.name.name.as_str()).collect();
                            if let Some(d) = crate::display::record_hole_refusal(&tpl, &td.name.name, &names) {
                                return Err(d);
                            }
                            None
                        }
                    }
                    TypeDeclBody::Enum(vs) if !vs.is_empty() && vs.iter().all(|v| v.member) => Some(format!(
                        "`{}` is a set, and a set takes no `@display`: it renders as its member does, by the \
                         member's own template or its structural form",
                        td.name.name
                    )),
                    TypeDeclBody::Enum(_) => Some(format!(
                        "an enum's templates are its variants': write `@display(\"...\")` before each variant of \
                         `{}` (`@display(\"buy\") Buy`), whose holes name its payload (`{{0}}`)",
                        td.name.name
                    )),
                    _ => Some(format!(
                        "`{}` is no record: `@display` marks a record `type` or an enum's variant, and an alias or \
                         a scalar renders as what it names",
                        td.name.name
                    )),
                };
                if let Some(msg) = refusal {
                    return Err(Diag::parse(tpl.span, msg));
                }
                td.span = tpl.span.merge(td.span);
                td.template = Some(tpl);
                return Ok(TopDecl::Type(td));
            }
            // `@positional type Row { ... }`: a record the JSON codecs carry
            // as an array of its fields in order (spec/api.md § Codecs). It
            // marks a struct and stacks with nothing.
            if matches!(&kind_tok, TokenKind::Ident(s) if s == "positional") {
                let at = self.expect(TokenKind::At, "@")?;
                self.bump(); // `positional`
                if leading_span.is_some() || form.is_some() || locality.is_some() {
                    return Err(Diag::parse(at.span, "`@positional` marks a `type`, and stacks with no other annotation"));
                }
                if !matches!(self.peek(), TokenKind::Type) {
                    return Err(Diag::parse(
                        self.peek_token().span,
                        "expected `type` after `@positional`: it marks a record (`@positional type Row { ... }`)",
                    ));
                }
                let mut td = self.parse_type_decl()?;
                if !matches!(td.body, TypeDeclBody::Struct(_)) {
                    return Err(Diag::parse(
                        at.span,
                        format!(
                            "`@positional` marks a record, and `{}` is no record: a positional record crosses JSON as \
                             an array of its fields, so it declares them (`@positional type {} {{ ... }}`)",
                            td.name.name, td.name.name
                        ),
                    ));
                }
                // a positional row has no keys, so no key is optional: every
                // declared field is an element (spec/api.md § Codecs)
                if let TypeDeclBody::Struct(fields) = &td.body {
                    if let Some(f) = fields.iter().find(|f| matches!(f.optional, FieldOptional::Declared { .. })) {
                        return Err(Diag::parse(
                            f.name.span,
                            format!(
                                "a positional record has no optional field: every field of it is an element \
                                 of its row, so `{}` takes no `?` (an absent element is a left-out tail, its \
                                 field's default)",
                                f.name.name
                            ),
                        ));
                    }
                }
                td.positional = true;
                td.span = at.span.merge(td.span);
                return Ok(TopDecl::Type(td));
            }
            // RFC #1995 E1b: `@wire_case(snake) type E = enum { ... };` spells
            // every variant of the enum in one case on the wire, for the
            // codecs and `E::name` / `E::parse` alike; a variant's own
            // `json:` key still wins (`enum_names::apply_wire_case`). It
            // marks an enum and stacks with nothing.
            if matches!(&kind_tok, TokenKind::Ident(s) if s == "wire_case") {
                let at = self.expect(TokenKind::At, "@")?;
                self.bump(); // `wire_case`
                if leading_span.is_some() || form.is_some() || locality.is_some() {
                    return Err(Diag::parse(at.span, "`@wire_case` marks an enum's `type`, and stacks with no other annotation"));
                }
                let cases = crate::enum_names::WireCase::WORDS.iter().map(|w| format!("`{w}`")).collect::<Vec<_>>().join(", ");
                self.expect(TokenKind::LParen, "(")?;
                let word = self.expect_ident("a case")?;
                let Some(case) = crate::enum_names::WireCase::of(&word.name) else {
                    return Err(Diag::parse(
                        word.span,
                        format!("`@wire_case({})`: the cases are {cases}", word.name),
                    ));
                };
                self.expect(TokenKind::RParen, ")")?;
                if !matches!(self.peek(), TokenKind::Type) {
                    return Err(Diag::parse(
                        self.peek_token().span,
                        "expected `type` after `@wire_case(...)`: it marks an enum (`@wire_case(snake) type E = enum { ... };`)",
                    ));
                }
                let mut td = self.parse_type_decl()?;
                // a generic enum's variants take no template (spec: `@display`
                // is not of a generic enum; the generated rendering would name
                // the bare type), so its text stays structural for now
                let generic = !td.generics.is_empty();
                match &mut td.body {
                    TypeDeclBody::Enum(vs) if !vs.iter().all(|v| v.member) => {
                        crate::enum_names::apply_wire_case(vs, case);
                        // GH #2451: an enum that declares how it is spelled
                        // on the wire has said how it is spelled: a
                        // payload-free variant with no `@display` of its own
                        // renders as its wire name (`to_string`, `+`, an
                        // f-string), as `api_encode` writes it, instead of
                        // `Type::Variant`. A variant with a payload keeps the
                        // structural form unless it declares a template.
                        for v in vs.iter_mut() {
                            if generic || v.member || v.template.is_some() || !v.fields.is_empty() {
                                continue;
                            }
                            let Some(key) = crate::json_gen::json_tag_key(v.tag.as_deref()) else { continue };
                            let literal = key.replace('{', "{{").replace('}', "}}");
                            v.template = Some(crate::display::parse_template(&literal, at.span, at.span)?);
                        }
                    }
                    TypeDeclBody::Enum(_) => {
                        return Err(Diag::parse(
                            at.span,
                            format!(
                                "`@wire_case` spells an enum's variants, and `{}` is a set: its members cross the \
                                 codecs named for their types, so there is no variant name to case",
                                td.name.name
                            ),
                        ));
                    }
                    _ => {
                        return Err(Diag::parse(
                            at.span,
                            format!(
                                "`@wire_case` spells an enum's variants on the wire, and `{}` is no enum; a record's \
                                 field is renamed by its `json:` tag",
                                td.name.name
                            ),
                        ));
                    }
                }
                td.span = at.span.merge(td.span);
                return Ok(TopDecl::Type(td));
            }
            let is_ffi = matches!(&kind_tok, TokenKind::Ident(s) if s == "ffi");
            let is_form = matches!(&kind_tok, TokenKind::Ident(s) if s == "form");
            let is_locality =
                matches!(&kind_tok, TokenKind::Ident(s) if s == "locality");
            // F.47: `export` is no keyword; the annotation reads it after `@`
            // like every other annotation name.
            let is_export = matches!(&kind_tok, TokenKind::Ident(s) if s == "export");
            // GH #18 item 1: `@bounded locus …` opts a locus into the
            // memory-bound proof; `@unbounded fn …` carves a free fn
            // out of it. Both are bare `@`-flags (no arglist).
            let is_bounded =
                matches!(&kind_tok, TokenKind::Ident(s) if s == "bounded");
            // #265 step 6: `@phase_effects(birth: {alloc}, run: {})`
            // on a locus — effects indexed by lifecycle phase.
            let is_phase_effects = matches!(&kind_tok,
                TokenKind::Ident(s) if s == "phase_effects");
            // GH #265: `@supervised locus` — supervision coverage.
            let is_supervised = matches!(&kind_tok,
                TokenKind::Ident(s) if s == "supervised");
            // GH #436: `@sealed locus` — state confinement.
            let is_sealed = matches!(&kind_tok,
                TokenKind::Ident(s) if s == "sealed");
            let is_repo = matches!(&kind_tok,
                TokenKind::Ident(s) if s == "repo");
            // F.69 (LN4): `@runs_under(P) locus` — the principal.
            let is_runs_under = matches!(&kind_tok,
                TokenKind::Ident(s) if s == "runs_under");
            // GH #723: the fn-level CONTRACT decorators — `@unbounded`,
            // `@hot`, `@budget(...)`, and the effect assertions
            // (`@no_syscall` … and the general `@effects(...)`). They
            // state orthogonal things, so they stack in any order and
            // are parsed as one run. The spelling is kept for the
            // fn-only diagnostic, which names the one that was written.
            let fn_deco_name: Option<String> = match &kind_tok {
                TokenKind::Ident(s) if Self::is_fn_decorator(s) => {
                    Some(s.clone())
                }
                _ => None,
            };
            if is_export {
                // WASM entry-inversion. `@export fn …` is a free-fn
                // module export; `@export locus …` is the persistent
                // singleton "app" whose methods are exported. Peek past
                // `@export` to decide which.
                let at = self.expect(TokenKind::At, "@")?;
                self.bump(); // consume `export`
                if matches!(self.peek(), TokenKind::Fn) {
                    if form.is_some() || locality.is_some() || export_locus {
                        return Err(Diag::parse(
                            at.span,
                            "`@export fn` can't stack with `@form(...)` / \
                             `@locality(...)` / `@export locus`",
                        ));
                    }
                    let mut fn_decl = self.parse_fn_decl_with_ffi(None, true)?;
                    if fn_decl.ffi.is_some() {
                        return Err(Diag::parse(
                            at.span,
                            "`@export` and `@ffi` are mutually exclusive — an \
                             FFI import is not a module export",
                        ));
                    }
                    fn_decl.export = true;
                    fn_decl.span = at.span.merge(fn_decl.span);
                    return Ok(TopDecl::Fn(fn_decl));
                }
                // `@export locus …` — mark and fall through to the
                // locus parse at the end of the annotation loop.
                if export_locus {
                    return Err(Diag::parse(
                        at.span,
                        "duplicate `@export` annotation",
                    ));
                }
                export_locus = true;
                leading_span = Some(match leading_span {
                    Some(s) => s.merge(at.span),
                    None => at.span,
                });
                continue;
            }
            if is_ffi {
                if form.is_some() || locality.is_some() {
                    return Err(Diag::parse(
                        self.peek_token().span,
                        "`@ffi(...)` is fn-only; it can't stack with \
                         `@form(...)` or `@locality(...)` (those precede \
                         `locus`)",
                    ));
                }
                let ffi = self.parse_ffi_annotation()?;
                if !matches!(self.peek(), TokenKind::Fn) {
                    return Err(Diag::parse(
                        self.peek_token().span,
                        "expected `fn` after `@ffi(...)` annotation",
                    ));
                }
                let mut fn_decl = self.parse_fn_decl_with_ffi(Some(ffi.clone()), true)?;
                fn_decl.span = ffi.span.merge(fn_decl.span);
                return Ok(TopDecl::Fn(fn_decl));
            }
            if is_supervised {
                let at = self.expect(TokenKind::At, "@")?;
                self.bump();
                supervised_locus = true;
                leading_span = Some(match leading_span {
                    Some(s) => s.merge(at.span),
                    None => at.span,
                });
                continue;
            }
            if is_repo {
                let at = self.expect(TokenKind::At, "@")?;
                self.bump(); // `repo`
                if repo_locus.is_some() {
                    return Err(Diag::parse(at.span, "a locus takes one `@repo(T)`"));
                }
                self.expect(TokenKind::LParen, "(")?;
                let ty = self.expect_ident("the type the repo holds")?;
                let close = self.expect(TokenKind::RParen, ")")?;
                let span = at.span.merge(close.span);
                repo_locus = Some(RepoAnnotation { ty, span });
                leading_span = Some(match leading_span {
                    Some(s) => s.merge(span),
                    None => span,
                });
                continue;
            }
            if is_runs_under {
                let at = self.expect(TokenKind::At, "@")?;
                self.bump(); // `runs_under`
                if runs_under.is_some() {
                    return Err(Diag::parse(at.span, "a locus runs under one principal: one `@runs_under(P)`"));
                }
                self.expect(TokenKind::LParen, "(")?;
                let p = self.expect_ident("the principal the locus runs under")?;
                let close = self.expect(TokenKind::RParen, ")")?;
                runs_under = Some(p);
                leading_span = Some(match leading_span {
                    Some(s) => s.merge(at.span.merge(close.span)),
                    None => at.span.merge(close.span),
                });
                continue;
            }
            if is_sealed {
                let at = self.expect(TokenKind::At, "@")?;
                self.bump();
                sealed_locus = true;
                leading_span = Some(match leading_span {
                    Some(s) => s.merge(at.span),
                    None => at.span,
                });
                continue;
            }
            if is_phase_effects {
                if phase_effects.is_some() {
                    return Err(Diag::parse(
                        self.peek_token().span,
                        "duplicate `@phase_effects` annotation",
                    ));
                }
                let pe = self.parse_phase_effects_annotation()?;
                leading_span = Some(match leading_span {
                    Some(s) => s.merge(pe.span),
                    None => pe.span,
                });
                phase_effects = Some(pe);
                continue;
            }
            if is_bounded {
                if bounded_locus {
                    return Err(Diag::parse(
                        self.peek_token().span,
                        "duplicate `@bounded` annotation",
                    ));
                }
                let at = self.expect(TokenKind::At, "@")?;
                self.bump(); // consume `bounded`
                bounded_locus = true;
                leading_span = Some(match leading_span {
                    Some(s) => s.merge(at.span),
                    None => at.span,
                });
                continue;
            }
            if let Some(deco_name) = &fn_deco_name {
                // GH #723: one run, any order. Each of these used to
                // parse the `fn` itself and return, so a second
                // decorator met a parser already past the point where
                // an `@` could appear — `@unbounded @no_syscall fn`
                // failed with "expected `fn` after `@unbounded`", and
                // the reverse order failed symmetrically. They are
                // orthogonal contracts (`@unbounded` speaks to the
                // memory-bound advisory, an effect assertion to the
                // reachable effect set), so they compose.
                //
                // All of them are fn-only: a locus opts *in* with
                // `@bounded`, and `@form(...)` / `@locality(...)` /
                // `@export locus` precede a `locus`.
                if form.is_some() || locality.is_some() || export_locus
                    || bounded_locus
                {
                    return Err(Diag::parse(
                        self.peek_token().span,
                        format!(
                            "`@{}` is fn-only; it can't stack with \
                             `@form(...)` / `@locality(...)` / `@bounded` / \
                             `@export locus` (those precede `locus`)",
                            deco_name
                        ),
                    ));
                }
                let decos = self.parse_fn_decorators(&mut depends)?;
                // RFC #330: a `depends:`-only `@effects(...)` precedes
                // a LOCUS, not a fn — dependence enters through
                // subscriptions. Fall through to the locus path,
                // carrying the clause.
                if depends.is_some()
                    && decos.is_contract_free()
                    && !matches!(self.peek(), TokenKind::Fn)
                {
                    continue;
                }
                if let Some(d) = &depends {
                    // Reaching here means a `fn` follows. A fn-level
                    // `depends:` has nothing to mean — dependence
                    // enters through subscriptions, declared per-locus
                    // — so reject it rather than parse it into
                    // silence. An annotation that parses and does
                    // nothing is the exact failure this surface
                    // exists to prevent.
                    return Err(Diag::parse(
                        d.span,
                        "`depends:` is a locus-level contract — put \
                         `@effects(depends: {…})` on the `locus`, not on \
                         a fn. Dependence enters through the \
                         subscriptions declared in the locus's `bus {}` \
                         block.",
                    ));
                }
                if !matches!(self.peek(), TokenKind::Fn) {
                    return Err(Diag::parse(
                        self.peek_token().span,
                        format!(
                            "expected `fn` after {} — `@unbounded`, `@hot`, \
                             `@budget(...)` and the effect assertions are \
                             contracts on a fn; a `locus` opts in with \
                             `@bounded` instead",
                            decos.written_list()
                        ),
                    ));
                }
                let mut fn_decl = self.parse_fn_decl_with_ffi(None, true)?;
                decos.apply_to_fn(&mut fn_decl);
                return Ok(TopDecl::Fn(fn_decl));
            }
            if is_form {
                if form.is_some() {
                    return Err(Diag::parse(
                        self.peek_token().span,
                        "duplicate `@form(...)` annotation; one form per \
                         locus",
                    ));
                }
                let f = self.parse_form_annotation()?;
                leading_span = Some(match leading_span {
                    Some(s) => s.merge(f.span),
                    None => f.span,
                });
                form = Some(f);
                continue;
            }
            if is_locality {
                if locality.is_some() {
                    return Err(Diag::parse(
                        self.peek_token().span,
                        "duplicate `@locality(...)` annotation; one per \
                         locus",
                    ));
                }
                let l = self.parse_locality_annotation()?;
                leading_span = Some(match leading_span {
                    Some(s) => s.merge(l.span),
                    None => l.span,
                });
                locality = Some(l);
                continue;
            }
            return Err(Diag::parse(
                self.peek_token().span,
                "expected `form`, `locality`, `bounded`, `unbounded`, \
                 `budget`, `sealed`, `runs_under`, `ffi`, `positional` or `wire_case` after `@`",
            ));
        }
        if form.is_some() || locality.is_some() || export_locus || bounded_locus
            || phase_effects.is_some() || supervised_locus || depends.is_some()
            || sealed_locus
            || repo_locus.is_some()
            || runs_under.is_some()
        {
            // Verify a `locus` (or contextual `main locus`)
            // follows.
            let next_is_locus = matches!(self.peek(), TokenKind::Locus);
            let next_is_main = matches!(
                self.peek(),
                TokenKind::Ident(s) if s == "main"
            );
            if !next_is_locus && !next_is_main {
                return Err(Diag::parse(
                    self.peek_token().span,
                    "expected `locus` (or `main locus`) after `@form(...)` \
                     / `@locality(...)` / `@bounded` / `@export` annotation",
                ));
            }
            let mut locus = self.parse_locus_decl()?;
            if let Some(s) = leading_span {
                locus.span = s.merge(locus.span);
            }
            locus.form = form;
            locus.locality = locality;
            locus.export = export_locus;
            locus.bounded = bounded_locus;
            locus.phase_effects = phase_effects;
            locus.depends = depends;
            locus.supervised = supervised_locus;
            locus.sealed = sealed_locus;
            locus.repo = repo_locus;
            locus.runs_under = runs_under;
            return Ok(TopDecl::Locus(locus));
        }
        // #382 phase 3: `domain wing = { delta, gamma };` — a
        // closed index domain for effect families. Registry-only,
        // like `effect` (the declaration IS the entry). Contextual.
        if matches!(self.peek(), TokenKind::Ident(s) if s == "domain")
            && matches!(self.peek_at(1), TokenKind::Ident(_))
        {
            self.bump();
            let name_tok = self.peek_token().clone();
            let TokenKind::Ident(dname) = &name_tok.kind else {
                unreachable!("peeked an ident")
            };
            let dname = dname.clone();
            self.bump();
            self.expect(TokenKind::Eq, "=")?;
            self.expect(TokenKind::LBrace, "{")?;
            let mut members: Vec<String> = Vec::new();
            while !matches!(self.peek(), TokenKind::RBrace) {
                let t = self.peek_token().clone();
                let TokenKind::Ident(m) = &t.kind else {
                    return Err(Diag::parse(
                        t.span,
                        "expected a domain member name".to_string(),
                    ));
                };
                members.push(m.clone());
                self.bump();
                if matches!(self.peek(), TokenKind::Comma) {
                    self.bump();
                }
            }
            self.expect(TokenKind::RBrace, "}")?;
            self.expect(TokenKind::Semi, ";")?;
            if members.is_empty() {
                return Err(Diag::parse(
                    name_tok.span,
                    format!(
                        "domain `{}` has no members — an empty index \
                         domain makes every family over it vacuous",
                        dname
                    ),
                ));
            }
            if self.domains.iter().any(|(n, _)| n == &dname) {
                return Err(Diag::parse(
                    name_tok.span,
                    format!("domain `{}` is declared more than once", dname),
                ));
            }
            self.domains.push((dname, members));
            return self.parse_top_decl();
        }
        // #345: `effect NAME;` declares a user effect class.
        // Contextual ident so `effect` stays usable as an identifier.
        // #382 phase 3: `effect NAME(domain);` declares an INDEXED
        // FAMILY — every instantiation `NAME(m)` interns as an
        // ordinary class, and `NAME(*)` as an auto-populated
        // composed class over all of them. The reduction keeps the
        // whole feature inside shipped machinery: masks, `only:`
        // complements (a domain member added later lands OUTSIDE
        // every existing contract — #354's fail-closed inherited,
        // not re-derived), cross-seed remap, did-you-mean.
        if matches!(self.peek(), TokenKind::Ident(s) if s == "effect")
            && matches!(self.peek_at(1), TokenKind::Ident(_))
        {
            self.bump();
            let name_tok = self.peek_token().clone();
            let TokenKind::Ident(name) = &name_tok.kind else {
                unreachable!("peeked an ident")
            };
            let name = name.clone();
            self.bump();
            // Family form: `effect NAME(domain);`.
            if matches!(self.peek(), TokenKind::LParen) {
                self.bump();
                let dom_tok = self.peek_token().clone();
                let TokenKind::Ident(dom) = &dom_tok.kind else {
                    return Err(Diag::parse(
                        dom_tok.span,
                        "expected a domain name inside `effect NAME(...)`",
                    ));
                };
                let dom = dom.clone();
                self.bump();
                self.expect(TokenKind::RParen, ")")?;
                self.expect(TokenKind::Semi, ";")?;
                let Some((_, members)) = self
                    .domains
                    .iter()
                    .find(|(n, _)| n == &dom)
                    .cloned()
                else {
                    return Err(Diag::parse(
                        dom_tok.span,
                        format!(
                            "effect family `{}` indexes domain `{}`, which \
                             is not declared in this file. Declare `domain \
                             {} = {{ … }};` above the family — index \
                             domains are closed and source-declared",
                            name, dom, dom
                        ),
                    ));
                };
                // Intern every instantiation as a declared class…
                let mut inst_classes = Vec::new();
                let mut last_idx = 0u16;
                for m in &members {
                    let full = format!("{}({})", name, m);
                    let idx = self.intern_effect(&full);
                    last_idx = idx;
                    if !self.declared_effects.contains(&idx) {
                        self.declared_effects.push(idx);
                    }
                    inst_classes.push(EffectClass::User(idx));
                }
                // …and `NAME(*)` as the composed union of them.
                let star = format!("{}(*)", name);
                let star_idx = self.intern_effect(&star);
                last_idx = last_idx.max(star_idx);
                self.effect_defs[star_idx as usize] =
                    Some(inst_classes);
                if !self.declared_effects.contains(&star_idx) {
                    self.declared_effects.push(star_idx);
                }
                if u32::from(last_idx) >= EffectClass::USER_CAPACITY {
                    return Err(Diag::parse(
                        name_tok.span,
                        format!(
                            "effect family `{}` over domain `{}` overflows \
                             the effect mask ({} classes available). \
                             Effect classes are a domain vocabulary — \
                             merge families or shrink the domain.",
                            name,
                            dom,
                            EffectClass::USER_CAPACITY
                        ),
                    ));
                }
                return self.parse_top_decl();
            }
            // #354: optional definition — `effect io = { a, b };`.
            let mut members: Option<Vec<EffectClass>> = None;
            if matches!(self.peek(), TokenKind::Eq) {
                self.bump();
                self.expect(TokenKind::LBrace, "{")?;
                let mut ms = Vec::new();
                while !matches!(self.peek(), TokenKind::RBrace) {
                    let t = self.peek_token().clone();
                    let TokenKind::Ident(m) = &t.kind else {
                        return Err(Diag::parse(
                            t.span,
                            "expected an effect class name".to_string(),
                        ));
                    };
                    let m = m.clone();
                    self.bump();
                    // #382 phase 3: members may be instantiations
                    // (`knowledge(delta)`).
                    let m = self.finish_class_name(m)?;
                    ms.push(
                        EffectClass::from_ident(&m).unwrap_or_else(|| {
                            EffectClass::User(self.intern_effect(&m))
                        }),
                    );
                    if matches!(self.peek(), TokenKind::Comma) {
                        self.bump();
                    }
                }
                self.expect(TokenKind::RBrace, "}")?;
                members = Some(ms);
            }
            self.expect(TokenKind::Semi, ";")?;
            // GH #436 follow-up: a built-in name may not be
            // redeclared. `EffectClass::from_ident` wins at every use
            // site, so the declaration is a silent no-op — the author
            // writes `effect secret_use;`, believes they declared a
            // class, and every claim naming it quietly means the
            // built-in instead. Rejecting is the only reading that
            // cannot mislead.
            if EffectClass::from_ident(&name).is_some() {
                return Err(Diag::parse(
                    name_tok.span,
                    format!(
                        "`{name}` is a BUILT-IN effect class and cannot \
                         be redeclared — the compiler already owns its \
                         identity, and a second declaration would be a \
                         silent no-op. Use it directly \
                         (`@effects(is: {{ {name} }})`, \
                         `effects({name})` in a claim), or pick another \
                         name."
                    ),
                ));
            }
            let idx = self.intern_effect(&name);
            if let Some(ms) = members {
                self.effect_defs[idx as usize] = Some(ms);
            }
            // Fail CLOSED on overflow. A class past the mask's
            // capacity has no bit, so it unions as PURE — and
            // `@effects(none: {it})` would then certify a fn that
            // reaches a declared source of it. A silently false
            // certificate is the one outcome this system must never
            // produce, so the declaration is an error instead.
            if u32::from(idx) >= EffectClass::USER_CAPACITY {
                return Err(Diag::parse(
                    name_tok.span,
                    format!(
                        "too many declared effect classes: `{}` is #{}, \
                         but the effect mask holds {}. Effect classes are \
                         a domain vocabulary, not a per-module taxonomy — \
                         merge the ones that travel together.",
                        name,
                        u32::from(idx) + 1,
                        EffectClass::USER_CAPACITY
                    ),
                ));
            }
            if !self.declared_effects.contains(&idx) {
                self.declared_effects.push(idx);
            }
            // No AST item: the declaration IS the registry entry.
            return self.parse_top_decl();
        }
        match self.peek() {
            TokenKind::Locus => self.parse_locus_decl().map(TopDecl::Locus),
            // F.55: perspectives were removed; `perspective` is a name
            // again, and a declaration that still opens with it is told
            // what replaces it.
            TokenKind::Ident(s) if s == "perspective" && matches!(self.peek_at(1), TokenKind::Ident(_)) => {
                Err(removed_perspective(self.peek_token().span, "`perspective`"))
            }
            TokenKind::Type => self.parse_type_decl().map(TopDecl::Type),
            TokenKind::Const => self.parse_const_decl().map(TopDecl::Const),
            TokenKind::Fn => self.parse_fn_decl(true).map(TopDecl::Fn),
            TokenKind::Interface => self.parse_interface_decl().map(TopDecl::Interface),
            // `topic` is a contextual keyword recognized only here
            // at top-level decl position. Lexes as `Ident("topic")`
            // everywhere else (struct field names, vars, etc.).
            TokenKind::Ident(s) if s == "topic" => {
                self.parse_topic_decl().map(TopDecl::Topic)
            }
            // `ring_layout Name { ... }` — shm-ring-interop Proposal B.
            // Contextual keyword, same pattern as `topic`.
            TokenKind::Ident(s) if s == "ring_layout" => {
                self.parse_ring_layout_decl().map(TopDecl::RingLayout)
            }
            // FUv0.8.2 #7 (2026-05-25): `target <name> { ... }` —
            // names the substrate + its capability profile.
            // Contextual keyword recognized only at top-level decl
            // position.
            TokenKind::Ident(s) if s == "target" => {
                self.parse_target_decl().map(TopDecl::Target)
            }
            // Phase 4 (C2): `fleet locus NAME { … }`. `fleet` is a word
            // only in front of `locus`; everywhere else it is a name.
            TokenKind::Ident(s)
                if s == "fleet" && matches!(self.peek_at(1), TokenKind::Locus) =>
            {
                self.parse_fleet_decl().map(TopDecl::Fleet)
            }
            // GH #382 phase 1: `group NAME = { member, ... };` —
            // declared claim vocabulary. Contextual keyword, same
            // pattern as `topic` / `target`.
            TokenKind::Ident(s) if s == "group" => {
                self.parse_group_decl().map(TopDecl::Group)
            }
            // GH #1109: `role NAME [includes ...];`, told from an
            // identifier named `role` by the name that follows.
            TokenKind::Ident(s)
                if s == "role" && matches!(self.peek_at(1), TokenKind::Ident(_)) =>
            {
                self.parse_role_decl().map(TopDecl::Role)
            }
            // F.69 (LN4): `principal NAME [holds ...];`, told from an
            // identifier named `principal` by the name that follows.
            TokenKind::Ident(s)
                if s == "principal" && matches!(self.peek_at(1), TokenKind::Ident(_)) =>
            {
                self.parse_principal_decl().map(TopDecl::Principal)
            }
            // GH #1417: `api NAME [requires: [..]] { rpc Locus::fn ...; }`,
            // told from an identifier named `api` by a name and then `{`
            // or the surface's `requires:`, or an imported surface's `from
            // openapi "…"` / `from mcp "…"`.
            TokenKind::Ident(s)
                if s == "api"
                    && matches!(self.peek_at(1), TokenKind::Ident(_))
                    && (matches!(self.peek_at(2), TokenKind::LBrace)
                        || (matches!(self.peek_at(2), TokenKind::Ident(r) if r == "requires")
                            && matches!(self.peek_at(3), TokenKind::Colon))
                        || (matches!(self.peek_at(2), TokenKind::Ident(r) if r == "from")
                            && matches!(self.peek_at(3), TokenKind::Ident(_))
                            && matches!(self.peek_at(4), TokenKind::StringLit(_)))) =>
            {
                self.parse_api_decl().map(TopDecl::Api)
            }
            // GH #1076: `unit NAME;` / `unit NAME = ...;`, told from an
            // identifier named `unit` by a name and then `=` or `;`.
            TokenKind::Ident(s)
                if s == "unit"
                    && matches!(self.peek_at(1), TokenKind::Ident(_))
                    && matches!(self.peek_at(2), TokenKind::Eq | TokenKind::Semi) =>
            {
                self.parse_unit_decl().map(TopDecl::Unit)
            }
            // #392 thread 2: a top-level `claims { }` block — the
            // LIBRARY tier: a seed swears about itself and its own
            // boundary, and the block travels with the import.
            // World law stays in `main locus`; a closing seed
            // writing this form is rejected at check.
            TokenKind::Ident(s) if s == "claims" => {
                self.parse_claims_block().map(TopDecl::Claims)
            }
            // GH #409: `constitution NAME [extends A, B] { ... }`.
            TokenKind::Ident(s) if s == "constitution" => {
                self.parse_constitution_decl().map(TopDecl::Constitution)
            }
            // `main locus Foo { ... }` — Phase 2 entry-point
            // marker. Same contextual-keyword pattern. The
            // following token must be `locus`.
            TokenKind::Ident(s) if s == "main" => {
                self.parse_locus_decl().map(TopDecl::Locus)
            }
            other => Err(Diag::parse(
                self.peek_token().span,
                format!("expected top-level declaration, got {:?}", other),
            )),
        }
    }

    /// FUv0.8.2 #7: parse `target <name> { cap.path, ... }`.
    ///
    /// Grammar:
    ///   target_decl       = 'target' , IDENT , '{' ,
    ///                       [ capability { ',' capability } [ ',' ] ] , '}'
    ///   capability        = IDENT { '.' IDENT }
    ///
    /// `target` is a contextual keyword recognized only at top-
    /// level decl position (same as `topic` / `main`).
    fn parse_target_decl(&mut self) -> Result<TargetDecl, Diag> {
        let kw_tok = self.peek_token().clone();
        let kw = match &kw_tok.kind {
            TokenKind::Ident(s) if s == "target" => {
                self.bump();
                kw_tok
            }
            _ => {
                return Err(Diag::parse(
                    kw_tok.span,
                    "expected `target` keyword",
                ));
            }
        };
        let name = self.expect_ident("target name")?;
        self.expect(TokenKind::LBrace, "{")?;
        let mut capabilities: Vec<Capability> = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace) {
            let cap = self.parse_capability()?;
            capabilities.push(cap);
            // Trailing comma optional; comma separator required
            // between caps. `}` ends the list.
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let close = self.expect(TokenKind::RBrace, "}")?;
        Ok(TargetDecl {
            name,
            capabilities,
            span: kw.span.merge(close.span),
            synthesized: false,
        })
    }

    /// GH #382 phase 1: `group NAME = { member, ... } [may_be_empty];`
    ///
    /// Grammar:
    ///   group_decl   = 'group' , IDENT , '=' , '{' ,
    ///                  [ group_member { ',' group_member } [ ',' ] ] ,
    ///                  '}' , [ 'may_be_empty' ] , ';'
    ///   group_member = IDENT { '::' IDENT } [ '::' '*' ]
    ///                | 'role' IDENT
    ///
    /// `group` and `may_be_empty` are contextual keywords. The glob
    /// is trailing-only and single-`*` — enumeration over a closed
    /// declared set, not a pattern language (mirrors the trailing
    /// `**` rule for bus subjects). Membership resolution (unknown
    /// name = error, vacuity) lives in `hale-types::claims`.
    /// GH #1417 (R4): `@gated(role: R)` is retired; the diagnostic sits on
    /// the `@` and names the replacement.
    fn gated_refusal(&self) -> Diag {
        Diag::parse(self.peek_token().span, RETIRED_GATED)
    }

    fn at_gated(&self) -> bool {
        self.at(&TokenKind::At) && matches!(self.peek_at(1), TokenKind::Ident(s) if s == "gated")
    }

    /// GH #1417: `@rpc` or `@rpc(requires: [ROLE, …])` on a locus fn.
    fn parse_rpc_annotation(&mut self) -> Result<RpcAttr, Diag> {
        let at = self.expect(TokenKind::At, "@")?;
        let kw = self.expect_ident("rpc")?;
        if !self.at(&TokenKind::LParen) {
            return Ok(RpcAttr { requires: Vec::new(), span: at.span.merge(kw.span) });
        }
        self.bump();
        if !matches!(self.peek(), TokenKind::Ident(s) if s == "requires") {
            return Err(Diag::parse(
                self.peek_token().span,
                "`@rpc` takes `requires: [<role>, …]`, or nothing: `@rpc`",
            ));
        }
        let requires = self.parse_requires_list()?;
        let close = self.expect(TokenKind::RParen, ")")?;
        Ok(RpcAttr { requires, span: at.span.merge(close.span) })
    }

    /// GH #1109: `role NAME;` or `role NAME includes A, B;` — declared
    /// authorization vocabulary. `role` is contextual (it is also the
    /// `unix(..., role: listen)` kwarg); here it is told by position:
    /// top level, followed by a name.
    fn parse_role_decl(&mut self) -> Result<RoleDecl, Diag> {
        let kw_tok = self.peek_token().clone();
        self.bump(); // `role`
        let name = self.expect_ident("role name")?;
        let mut includes = Vec::new();
        if matches!(self.peek(), TokenKind::Ident(s) if s == "includes") {
            self.bump();
            loop {
                includes.push(self.expect_qualified_ident("included role name")?);
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
        }
        let semi = self.expect(TokenKind::Semi, ";")?;
        Ok(RoleDecl {
            doc: crate::ast::Doc::NONE,
            name,
            includes,
            span: kw_tok.span.merge(semi.span),
        })
    }

    /// F.69 (LN4): `principal NAME;` or `principal NAME holds A, B;` —
    /// the `runs_under` relation's vocabulary. `principal` is contextual;
    /// here it is told by position: top level, followed by a name.
    fn parse_principal_decl(&mut self) -> Result<PrincipalDecl, Diag> {
        let kw_tok = self.peek_token().clone();
        self.bump(); // `principal`
        let name = self.expect_ident("principal name")?;
        let mut holds = Vec::new();
        if matches!(self.peek(), TokenKind::Ident(s) if s == "holds") {
            self.bump();
            loop {
                holds.push(self.expect_ident("held principal name")?);
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
        }
        let semi = self.expect(TokenKind::Semi, ";")?;
        Ok(PrincipalDecl {
            doc: crate::ast::Doc::NONE,
            name,
            holds,
            span: kw_tok.span.merge(semi.span),
        })
    }

    /// GH #1417: `api NAME [requires: [ROLE, …]] { rpc Locus::fn
    /// [requires: [ROLE, …]]; … }` — a surface (spec/api.md § Surfaces and
    /// their rows). `api` and `rpc` are contextual; the locus may be
    /// qualified (`rpc lib::Orders::cancel;`), its last segment being the
    /// handler. A `requires` on the surface is the default of its rows: a
    /// row that writes none holds it, and one that writes its own
    /// (`requires: []` included) holds that instead. The row is what every
    /// later pass reads, so the default is resolved here.
    ///
    /// An imported surface (spec/api.md § Imported surfaces) names where it
    /// came from, `api NAME from openapi "…" { … }` or `from mcp "…"`, and
    /// its rows name their shape and no handler: `rpc name(Request) ->
    /// Response wire: "…";`, the request and the response each optional.
    fn parse_api_decl(&mut self) -> Result<ApiDecl, Diag> {
        let kw = self.bump(); // `api`
        let name = self.expect_ident("surface name")?;
        let source = if matches!(self.peek(), TokenKind::Ident(s) if s == "from") {
            let from = self.bump();
            let kind = self.expect_ident("`openapi` or `mcp`")?;
            if kind.name != "openapi" && kind.name != "mcp" {
                return Err(Diag::parse(
                    kind.span,
                    format!(
                        "an imported surface is `from openapi \"…\"` or `from mcp \"…\"`, got `from {}`",
                        kind.name
                    ),
                ));
            }
            let at = self.peek_token().span;
            let location = self.expect_string_literal("the document an imported surface was read from")?;
            Some(ApiSource { kind, location, span: from.span.merge(at) })
        } else {
            None
        };
        let default_requires = if matches!(self.peek(), TokenKind::Ident(s) if s == "requires") {
            Some(self.parse_requires_list()?)
        } else {
            None
        };
        self.expect(TokenKind::LBrace, "{")?;
        let mut rows = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace) {
            let tok = self.peek_token().clone();
            if !matches!(&tok.kind, TokenKind::Ident(s) if s == "rpc") {
                return Err(Diag::parse(
                    tok.span,
                    format!("an `api` block holds `rpc Locus::fn;` rows, got {:?}", tok.kind),
                ));
            }
            self.bump(); // `rpc`
            let first = self.expect_ident("the handler's locus")?;
            if self.at(&TokenKind::LParen) {
                let row = self.parse_signature_row(tok.span, first, default_requires.as_ref())?;
                rows.push(row);
                continue;
            }
            let mut segs = vec![first];
            while self.eat(&TokenKind::ColonColon) {
                segs.push(self.expect_member_name("a name after `::`")?);
            }
            if segs.len() < 2 {
                return Err(Diag::parse(
                    segs[0].span,
                    format!(
                        "`rpc {}` names no handler: a row names a locus fn as `Locus::fn`",
                        segs[0].name
                    ),
                ));
            }
            let method = segs.pop().expect("two segments");
            let written = segs.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join("::");
            let locus = Ident::new(written.clone(), segs[0].span.merge(segs[segs.len() - 1].span));
            let route = if matches!(self.peek(), TokenKind::Ident(s) if s == "at") {
                let at = self.bump();
                let lit = self.peek_token().span;
                let text = self.expect_string_literal("the route, `METHOD /path`")?;
                let mut end = lit;
                let mut status = None;
                if matches!(self.peek(), TokenKind::Ident(s) if s == "status") {
                    self.bump();
                    self.expect(TokenKind::Colon, ":")?;
                    let n = self.peek_token().clone();
                    let TokenKind::IntLit(v) = n.kind else {
                        return Err(Diag::parse(n.span, "`status:` takes an integer, the success status of the route"));
                    };
                    self.bump();
                    end = n.span;
                    status = Some(v as i64);
                }
                Some(RpcRoute { text, status, span: at.span.merge(end) })
            } else {
                None
            };
            let requires = if matches!(self.peek(), TokenKind::Ident(s) if s == "requires") {
                self.parse_requires_list()?
            } else {
                default_requires.clone().unwrap_or_default()
            };
            let semi = self.expect(TokenKind::Semi, ";")?;
            rows.push(RpcRow { doc: crate::ast::Doc::NONE, locus, written, method, requires, span: tok.span.merge(semi.span), signature: None, route });
        }
        let close = self.expect(TokenKind::RBrace, "}")?;
        Ok(ApiDecl { doc: crate::ast::Doc::NONE, name, rows, span: kw.span.merge(close.span), origin: None, source })
    }

    /// The rest of a signature row after its name: `(Request) [->
    /// Response] [wire: "…"] [requires: [ROLE, …]];`.
    fn parse_signature_row(
        &mut self,
        start: Span,
        name: Ident,
        default_requires: Option<&Vec<Ident>>,
    ) -> Result<RpcRow, Diag> {
        self.expect(TokenKind::LParen, "(")?;
        let request = if self.at(&TokenKind::RParen) { None } else { Some(self.parse_type_expr()?) };
        self.expect(TokenKind::RParen, ")")?;
        let response = if self.eat(&TokenKind::Arrow) { Some(self.parse_type_expr()?) } else { None };
        let mut wire = None;
        let mut requires = None;
        loop {
            match self.peek() {
                TokenKind::Ident(s) if s == "wire" && wire.is_none() => {
                    self.bump();
                    self.expect(TokenKind::Colon, ":")?;
                    wire = Some(self.expect_string_literal("the operation's name at its endpoint")?);
                }
                TokenKind::Ident(s) if s == "requires" && requires.is_none() => {
                    requires = Some(self.parse_requires_list()?);
                }
                _ => break,
            }
        }
        let semi = self.expect(TokenKind::Semi, ";")?;
        Ok(RpcRow {
            doc: crate::ast::Doc::NONE,
            locus: Ident::new(String::new(), name.span),
            written: String::new(),
            method: name,
            requires: requires.unwrap_or_else(|| default_requires.cloned().unwrap_or_default()),
            span: start.merge(semi.span),
            signature: Some(RpcSignature { request, response, wire }),
            route: None,
        })
    }

    /// GH #1417: `requires: [ROLE, …]`, the roles a caller of a row (or a
    /// subscriber of a hub's stream) must hold. The list may be empty.
    fn parse_requires_list(&mut self) -> Result<Vec<Ident>, Diag> {
        self.bump(); // `requires`
        self.expect(TokenKind::Colon, ":")?;
        if !self.at(&TokenKind::LBracket) {
            return Err(Diag::parse(
                self.peek_token().span,
                "`requires:` takes its roles in brackets: `requires: [trader]`",
            ));
        }
        self.bump();
        let mut roles = Vec::new();
        while !self.at(&TokenKind::RBracket) {
            // T1: a role another seed declares is named through its
            // import alias (`lib::reader`), its path joined into one
            // name; the rename pass collapses it to the role
            roles.push(self.expect_qualified_ident("role name")?);
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RBracket, "]")?;
        Ok(roles)
    }

    /// GH #1076: `unit NAME;` or `unit NAME = FACTOR [TARGET];`, where
    /// FACTOR is a positive integer or `N/D`, and TARGET the unit it
    /// is a multiple of (none: the pure number, `unit pct = 1/100;`).
    /// The magnitude and the target may be written apart
    /// (`1_000 ns`) or together (`1_000ns`, one literal token); the
    /// two spellings mean the same.
    fn parse_unit_decl(&mut self) -> Result<UnitDecl, Diag> {
        let kw = self.bump(); // `unit`
        let name = self.expect_ident("unit name")?;
        if self.at(&TokenKind::Semi) {
            let semi = self.bump();
            return Ok(UnitDecl {
                name,
                equation: None,
                span: kw.span.merge(semi.span),
                id: NodeId::NONE,
            });
        }
        self.expect(TokenKind::Eq, "=")?;
        let start = self.peek_token().span;
        let (num, mut target) = self.parse_unit_magnitude("unit factor")?;
        let mut den = 1;
        if target.is_none() && self.eat(&TokenKind::Slash) {
            let (d, t) = self.parse_unit_magnitude("unit factor's denominator")?;
            den = d;
            target = t;
        }
        if target.is_none() {
            if let TokenKind::Ident(t) = self.peek().clone() {
                let span = self.bump().span;
                target = Some(Ident::new(t, span));
            }
        }
        let end = self.tokens[self.pos - 1].span;
        let semi = self.expect(TokenKind::Semi, ";")?;
        Ok(UnitDecl {
            name,
            equation: Some(UnitEquation {
                num,
                den,
                target,
                span: start.merge(end),
                id: NodeId::NONE,
            }),
            span: kw.span.merge(semi.span),
            id: NodeId::NONE,
        })
    }

    /// GH #1076: a positive integer magnitude, alone (`100`) or with a
    /// unit written against it in one literal token (`100ms`,
    /// `1024KiB`), which comes back as the second element. A unit
    /// written apart (`100 ms`) is the caller's to read.
    fn parse_unit_magnitude(&mut self, what: &str) -> Result<(u64, Option<Ident>), Diag> {
        let tok = self.peek_token().clone();
        let suffix = |len: usize| {
            let end = tok.span.end.as_usize();
            Span::new(end - len, end)
        };
        let (n, unit) = match &tok.kind {
            TokenKind::IntLit(n) => (*n, None),
            TokenKind::QuantityLit(n, s) => (
                i64::try_from(*n).map_err(|_| {
                    Diag::parse(tok.span, format!("a {what} is at most `Int`'s max (9223372036854775807)"))
                })?,
                Some(Ident::new(s.clone(), suffix(s.len()))),
            ),
            other => {
                return Err(Diag::parse(
                    tok.span,
                    format!("expected a positive integer {what}, got {other:?}"),
                ));
            }
        };
        if n <= 0 {
            return Err(Diag::parse(
                tok.span,
                format!("a {what} must be positive: zero relates no unit to another"),
            ));
        }
        self.bump();
        Ok((n as u64, unit))
    }

    fn parse_group_decl(&mut self) -> Result<GroupDecl, Diag> {
        let kw_tok = self.peek_token().clone();
        match &kw_tok.kind {
            TokenKind::Ident(s) if s == "group" => {
                self.bump();
            }
            _ => {
                return Err(Diag::parse(
                    kw_tok.span,
                    "expected `group` keyword",
                ));
            }
        }
        let name = self.expect_ident("group name")?;
        self.expect(TokenKind::Eq, "=")?;
        // F.69 (GH #2223): the right-hand side is a member list, or a
        // set difference whose base is `program` or a declared group:
        // `program except { a, b }`, `wide except { narrow }`.
        let (base, members) = match self.peek() {
            TokenKind::LBrace => (GroupBase::Members, self.parse_group_member_list()?),
            TokenKind::Ident(s) if s == PROGRAM_GROUP => {
                self.bump();
                (GroupBase::Program, Vec::new())
            }
            TokenKind::Ident(_) => {
                let base = self.expect_ident("group name")?;
                (GroupBase::Group(base), Vec::new())
            }
            _ => {
                return Err(Diag::parse(
                    self.peek_token().span,
                    "expected `{` (a member list), `program` or a group \
                     name after `=` in a group declaration",
                ));
            }
        };
        let except = match self.peek() {
            TokenKind::Ident(s) if s == "except" => {
                if matches!(base, GroupBase::Members) {
                    return Err(Diag::parse(
                        self.peek_token().span,
                        "a difference's base is `program` or a declared group: declare the \
                         member list as a group and write `group g = that except { … };`",
                    ));
                }
                self.bump();
                if !matches!(self.peek(), TokenKind::LBrace) {
                    return Err(Diag::parse(
                        self.peek_token().span,
                        "expected `{` after `except`: the exclusions are a \
                         member list (`program except { cli, main }`)",
                    ));
                }
                let ex = self.parse_group_member_list()?;
                if ex.is_empty() {
                    return Err(Diag::parse(
                        self.peek_token().span,
                        "`except { }` excludes nothing; drop it or name what \
                         the group leaves out",
                    ));
                }
                ex
            }
            _ => {
                if !matches!(base, GroupBase::Members) {
                    return Err(Diag::parse(
                        self.peek_token().span,
                        "a group written as a base alone is an alias; write \
                         `except { … }` after it, or list its members in \
                         braces",
                    ));
                }
                Vec::new()
            }
        };
        let may_be_empty = match self.peek() {
            TokenKind::Ident(s) if s == "may_be_empty" => {
                self.bump();
                true
            }
            _ => false,
        };
        let semi = self.expect(TokenKind::Semi, ";")?;
        Ok(GroupDecl {
            name,
            members,
            base,
            except,
            may_be_empty,
            span: kw_tok.span.merge(semi.span),
            id: NodeId::NONE,
            doc: Doc::NONE,
        })
    }

    /// A group operand of a claim form (`what`, for the diagnostic): a
    /// group name, or — F.69 (GH #2223) — a difference written inline,
    /// `program except { … }` / `NAME except { … }`. An inline difference
    /// is declared as a group of this program (`synth_groups`, one per
    /// distinct spelling) and the operand names it, so every later stage
    /// reads one group kind; the name is unspeakable in source and
    /// carries the spelling for diagnostics
    /// (`ast::inline_difference_name`).
    fn parse_group_operand(&mut self, what: &str) -> Result<Ident, Diag> {
        let head = self.expect_ident(what)?;
        if !matches!(self.peek(), TokenKind::Ident(s) if s == "except") {
            return Ok(head);
        }
        let except_tok = self.peek_token().clone();
        self.bump(); // `except`
        if !matches!(self.peek(), TokenKind::LBrace) {
            return Err(Diag::parse(
                self.peek_token().span,
                "expected `{` after `except`: the exclusions are a member \
                 list (`program except { cli, main }`)",
            ));
        }
        let except = self.parse_group_member_list()?;
        if except.is_empty() {
            return Err(Diag::parse(
                except_tok.span,
                "`except { }` excludes nothing; drop it or name what the \
                 set leaves out",
            ));
        }
        let end = except.last().map(|m| m.span).unwrap_or(except_tok.span);
        let span = head.span.merge(end);
        let name = inline_difference_name(&head.name, &except);
        if !self.synth_groups.iter().any(|g| g.name.name == name) {
            let base = if head.name == PROGRAM_GROUP {
                GroupBase::Program
            } else {
                GroupBase::Group(head.clone())
            };
            self.synth_groups.push(GroupDecl {
                name: Ident::new(name.clone(), span),
                members: Vec::new(),
                base,
                except,
                may_be_empty: false,
                span,
                id: NodeId::NONE,
                doc: Doc::NONE,
            });
        }
        Ok(Ident::new(name, span))
    }

    /// `{ member, … }` of a group declaration or its `except`.
    fn parse_group_member_list(&mut self) -> Result<Vec<GroupMember>, Diag> {
        self.expect(TokenKind::LBrace, "{")?;
        let mut members = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace) {
            members.push(self.parse_group_member()?);
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RBrace, "}")?;
        Ok(members)
    }

    /// One group member: `Name`, `alias::Name`, or `alias::*`.
    fn parse_group_member(&mut self) -> Result<GroupMember, Diag> {
        let head = self.expect_ident("group member name")?;
        if head.name == "role" && matches!(self.peek(), TokenKind::Ident(_)) {
            let role = self.expect_ident("role name after `role`")?;
            let span = head.span.merge(role.span);
            return Ok(GroupMember { segments: vec![role], glob: false, role: true, head: GroupHead::Unbound, span });
        }
        let mut segments = vec![head.clone()];
        let mut glob = false;
        let mut end_span = head.span;
        while self.eat(&TokenKind::ColonColon) {
            match self.peek() {
                TokenKind::Star => {
                    let t = self.peek_token().clone();
                    self.bump();
                    end_span = t.span;
                    glob = true;
                    // Trailing-only: `a::*::b` is a parse error.
                    if matches!(self.peek(), TokenKind::ColonColon) {
                        return Err(Diag::parse(
                            self.peek_token().span,
                            "`*` must be the last segment of a group \
                             member — the glob is trailing-only, like \
                             `**` in bus subjects",
                        ));
                    }
                    break;
                }
                _ => {
                    let seg =
                        self.expect_ident("group member segment after `::`")?;
                    end_span = seg.span;
                    segments.push(seg);
                }
            }
        }
        Ok(GroupMember {
            segments,
            glob,
            role: false,
            head: GroupHead::Unbound,
            span: head.span.merge(end_span),
        })
    }

    /// GH #382 phase 1: `claims { NAME: forbid reaches(A, B)
    /// [via { calls, bus }]; ... }` — the main-locus claims block.
    ///
    /// Grammar:
    ///   claims_block = 'claims' , '{' , { claim_entry } , '}'
    ///   claim_entry  = IDENT , ':' , claim_form , ';'
    ///   claim_form   = 'forbid' , 'reaches' , '(' , claim_set ,
    ///                  ',' , claim_set , ')' , [ via_clause ]
    ///   claim_set    = IDENT | 'effects' , '(' , IDENT , ')'
    ///   via_clause   = 'via' , '{' , IDENT { ',' IDENT } , '}'
    ///
    /// All introducers are contextual keywords, discriminated by
    /// position exactly as `unix` is in a bindings entry. The
    /// "must be inside `main locus`" check fires in
    /// `parse_locus_decl` (parallel to bindings/placement).
    /// GH #409: `constitution NAME [extends A [, B]*] { claim; ... }`.
    ///
    /// The body is the same claim grammar as a `claims { }` block —
    /// a constitution IS a claimset, just a named and reusable one —
    /// minus `adopt`, which belongs to the entrypoint that closes the
    /// world rather than to a claimset being composed.
    fn parse_constitution_decl(
        &mut self,
    ) -> Result<ConstitutionDecl, Diag> {
        let kw = self.peek_token().clone();
        self.bump(); // `constitution`
        let name = self.expect_ident("constitution name")?;
        let mut extends = Vec::new();
        if matches!(self.peek(), TokenKind::Ident(s) if s == "extends") {
            self.bump();
            loop {
                extends.push(self.expect_constitution_ref("base constitution")?);
                if matches!(self.peek(), TokenKind::Comma) {
                    self.bump();
                    continue;
                }
                break;
            }
        }
        self.expect(TokenKind::LBrace, "{")?;
        let mut entries = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace) {
            if matches!(self.peek(), TokenKind::Ident(s) if s == "adopt")
            {
                return Err(Diag::parse(
                    self.peek_token().span,
                    "`adopt` belongs to a main locus's `claims` block, \
                     not to a constitution — compose claimsets with \
                     `extends` instead"
                        .to_string(),
                ));
            }
            let n = self.expect_ident("claim name")?;
            self.expect(TokenKind::Colon, ":")?;
            let form = self.parse_claim_form()?;
            let semi = self.expect(TokenKind::Semi, ";")?;
            entries.push(ClaimDecl {
                name: n.clone(),
                form,
                span: n.span.merge(semi.span),
                doc: Doc::NONE,
            });
        }
        let close = self.expect(TokenKind::RBrace, "}")?;
        Ok(ConstitutionDecl {
            name,
            extends,
            entries,
            span: kw.span.merge(close.span),
            doc: Doc::NONE,
        })
    }

    fn parse_claims_block(&mut self) -> Result<ClaimsBlock, Diag> {
        let kw_tok = self.peek_token().clone();
        self.bump(); // consume `claims` ident
        self.expect(TokenKind::LBrace, "{")?;
        let mut entries = Vec::new();
        let mut adopts = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace) {
            // GH #409: `adopt Core;` — pull in a named constitution.
            // It sits inside `claims { }` rather than beside it so
            // that all of a main's law reads in one place, adopted
            // and local alike.
            if matches!(self.peek(), TokenKind::Ident(s) if s == "adopt")
            {
                self.bump();
                let n = self.expect_constitution_ref("constitution name")?;
                self.expect(TokenKind::Semi, ";")?;
                adopts.push(n);
                continue;
            }
            let name = self.expect_ident("claim name")?;
            self.expect(TokenKind::Colon, ":")?;
            let form = self.parse_claim_form()?;
            let semi = self.expect(TokenKind::Semi, ";")?;
            entries.push(ClaimDecl {
                name: name.clone(),
                form,
                span: name.span.merge(semi.span),
                doc: Doc::NONE,
            });
        }
        let close = self.expect(TokenKind::RBrace, "}")?;
        Ok(ClaimsBlock {
            entries,
            adopts,
            lib_tier: false,
            span: kw_tok.span.merge(close.span),
        })
    }

    fn parse_claim_form(&mut self) -> Result<ClaimForm, Diag> {
        let verb_tok = self.peek_token().clone();
        let verb = match &verb_tok.kind {
            TokenKind::Ident(s) => s.clone(),
            other => {
                return Err(Diag::parse(
                    verb_tok.span,
                    format!(
                        "expected a claim verb (`forbid`, `only`, \
                         `bound`, `require`, `cover`, `count`), got {:?}",
                        other
                    ),
                ));
            }
        };
        match verb.as_str() {
            "forbid" => self.parse_forbid_form(),
            "only" => self.parse_only_edges_form(),
            "bound" => self.parse_bound_form(),
            "require" => self.parse_require_form(),
            "cover" => self.parse_cover_form(),
            "count" => self.parse_count_form(),
            other => Err(Diag::parse(
                verb_tok.span,
                format!(
                    "unknown claim verb `{}` — the verbs are `forbid`, \
                     `only`, `bound`, `require`, `cover`, `count` \
                     (GH #382)",
                    other
                ),
            )),
        }
    }

    /// F.69 (GH #2224): the rest of `forbid builds(G, Type { field, … })`
    /// after `builds` — a group operand, a type path and the fields a
    /// literal of the type must not set, at least one. Each refusal names
    /// what the form expects where it stopped.
    fn parse_forbid_builds_rest(&mut self) -> Result<ClaimForm, Diag> {
        self.expect(TokenKind::LParen, "(")?;
        let group = self.parse_group_operand("group name in `forbid builds(G, Type { field, … })`")?;
        self.expect(TokenKind::Comma, "`,` and a type path after the group in `forbid builds(G, Type { field, … })`")?;
        let ty_tok = self.peek_token().clone();
        if !matches!(ty_tok.kind, TokenKind::Ident(_)) {
            return Err(Diag::parse(
                ty_tok.span,
                format!(
                    "expected a type path after the group in `forbid builds(G, Type {{ field, … }})` \
                     — the locus or struct type whose literals the law is about \
                     (`std::http::BodyReader`, `Credential`). Got {:?}",
                    ty_tok.kind
                ),
            ));
        }
        let ty = self.parse_qualified_name()?;
        let brace_tok = self.peek_token().clone();
        if !matches!(brace_tok.kind, TokenKind::LBrace) {
            return Err(Diag::parse(
                brace_tok.span,
                format!(
                    "expected `{{` and the fields a literal of `{}` must not set, as in \
                     `forbid builds(G, {} {{ field, … }})`. Got {:?}",
                    ty.segments.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join("::"),
                    ty.segments.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join("::"),
                    brace_tok.kind
                ),
            ));
        }
        self.bump(); // `{`
        let mut fields: Vec<Ident> = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace) {
            let f = self.expect_ident("field name in `forbid builds(G, Type { field, … })`")?;
            fields.push(f);
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let close = self.expect(TokenKind::RBrace, "}")?;
        if fields.is_empty() {
            return Err(Diag::parse(
                brace_tok.span.merge(close.span),
                "`{ }` names no field: name the field(s) a literal of the type must not set \
                 (`forbid builds(G, std::http::BodyReader { bearer })`)",
            ));
        }
        self.expect(TokenKind::RParen, ")")?;
        Ok(ClaimForm::ForbidBuilds { group, ty, fields })
    }

    /// F.69 (GH #2226): the rest of `forbid flows(Source, args(Sinks))`
    /// after `flows` — a type path, optionally `.field`, then `args(…)`
    /// around a group operand or a stdlib module written inline
    /// (`args(std::log::*)`). Each refusal names what the form expects
    /// where it stopped.
    fn parse_forbid_flows_rest(&mut self) -> Result<ClaimForm, Diag> {
        self.expect(TokenKind::LParen, "(")?;
        let ty_tok = self.peek_token().clone();
        if !matches!(ty_tok.kind, TokenKind::Ident(_)) {
            return Err(Diag::parse(
                ty_tok.span,
                format!(
                    "expected the source after `forbid flows(` — a type's field \
                     (`Request.prompt`) or a whole type (`std::secret::Credential`). Got {:?}",
                    ty_tok.kind
                ),
            ));
        }
        let ty = self.parse_qualified_name()?;
        let field = if self.eat(&TokenKind::Dot) {
            Some(self.expect_ident("field name after `.` in `forbid flows(Type.field, args(G))`")?)
        } else {
            None
        };
        let comma_tok = self.peek_token().clone();
        if !matches!(comma_tok.kind, TokenKind::Comma) {
            return Err(Diag::parse(
                comma_tok.span,
                format!(
                    "expected `,` and the sinks after the source in `forbid flows(Source, args(G))` \
                     (a field is `Type.field`). Got {:?}",
                    comma_tok.kind
                ),
            ));
        }
        self.bump(); // `,`
        let args_tok = self.peek_token().clone();
        if !matches!(&args_tok.kind, TokenKind::Ident(s) if s == "args") {
            return Err(Diag::parse(
                args_tok.span,
                format!(
                    "expected `args(G)` after the source in `forbid flows(Source, args(G))`: the \
                     law is about the arguments a member of `G` is passed. Got {:?}",
                    args_tok.kind
                ),
            ));
        }
        self.bump(); // `args`
        self.expect(TokenKind::LParen, "( after `args`")?;
        // A group's name, or a stdlib module inline (`args(std::log::*)`):
        // the implicit group of that one member, named by its spelling,
        // as `avoiding` reads one.
        let sinks = if matches!(self.peek_at(1), TokenKind::ColonColon) {
            let m = self.parse_group_member()?;
            if !m.glob || m.segments.first().map(|s| s.name.as_str()) != Some("std") {
                return Err(Diag::parse(
                    m.span,
                    format!(
                        "`args({})`: an inline sink names a stdlib module (`args(std::log::*)`); \
                         name any other set as a group (`group sinks = {{ … }};`, `args(sinks)`)",
                        m.display()
                    ),
                ));
            }
            Ident::new(m.display(), m.span)
        } else {
            self.parse_group_operand("group name in `args(G)` of `forbid flows(Source, args(G))`")?
        };
        self.expect(TokenKind::RParen, ") after the sinks")?;
        self.expect(TokenKind::RParen, ")")?;
        Ok(ClaimForm::ForbidFlows { ty, field, sinks })
    }

    fn parse_forbid_form(&mut self) -> Result<ClaimForm, Diag> {
        self.bump(); // `forbid`
        let rel_tok = self.peek_token().clone();
        match &rel_tok.kind {
            TokenKind::Ident(s) if s == "reaches" => {
                self.bump();
            }
            // F.69 (GH #2224): `forbid builds(G, Type { field, … })`.
            TokenKind::Ident(s) if s == "builds" => {
                self.bump();
                return self.parse_forbid_builds_rest();
            }
            // F.69 (GH #2226): `forbid flows(Source, args(Sinks))`.
            TokenKind::Ident(s) if s == "flows" => {
                self.bump();
                return self.parse_forbid_flows_rest();
            }
            // F.69 (LN4): `forbid concurrent(e₁, e₂) [invariant Q]`.
            TokenKind::Ident(s) if s == "concurrent" => {
                self.bump();
                self.expect(TokenKind::LParen, "(")?;
                let a = self.parse_temporal_event("forbid concurrent(e₁, e₂)")?;
                self.expect(TokenKind::Comma, "`,` and the second event of `forbid concurrent(e₁, e₂)`")?;
                let b = self.parse_temporal_event("forbid concurrent(e₁, e₂)")?;
                self.expect(TokenKind::RParen, ")")?;
                let invariant = self.parse_temporal_invariant()?;
                return Ok(ClaimForm::Temporal { form: TemporalForm::Concurrent(a, b), invariant });
            }
            other => {
                return Err(Diag::parse(
                    rel_tok.span,
                    format!(
                        "expected `reaches`, `builds`, `flows` or `concurrent` after `forbid`, got {:?}",
                        other
                    ),
                ));
            }
        }
        self.expect(TokenKind::LParen, "(")?;
        let src = self.parse_claim_set()?;
        self.expect(TokenKind::Comma, ",")?;
        let dst = self.parse_claim_set()?;
        self.expect(TokenKind::RParen, ")")?;
        // Optional modifiers, any order: `via { calls, bus }`,
        // `during <phase>`, `avoiding <group>`. Absent `via` = the
        // full composition (more edges — the conservative
        // direction).
        let mut via_calls = true;
        let mut via_bus = true;
        let mut during: Option<Ident> = None;
        let mut avoiding: Option<Ident> = None;
        loop {
            match self.peek() {
                TokenKind::Ident(s) if s == "via" => {
                    let via_tok = self.peek_token().clone();
                    self.bump();
                    self.expect(TokenKind::LBrace, "{")?;
                    via_calls = false;
                    via_bus = false;
                    while !matches!(self.peek(), TokenKind::RBrace) {
                        let tok = self.peek_token().clone();
                        match &tok.kind {
                            TokenKind::Ident(s) if s == "bus" => {
                                self.bump();
                                via_bus = true;
                            }
                            TokenKind::Ident(s) if s == "calls" => {
                                self.bump();
                                via_calls = true;
                            }
                            other => {
                                return Err(Diag::parse(
                                    tok.span,
                                    format!(
                                        "unknown relation {:?} in `via` \
                                         — the composable relations are \
                                         `calls` and `bus`",
                                        other
                                    ),
                                ));
                            }
                        }
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect(TokenKind::RBrace, "}")?;
                    if !via_calls && !via_bus {
                        return Err(Diag::parse(
                            via_tok.span,
                            "`via` must name at least one relation \
                             (`calls`, `bus`)",
                        ));
                    }
                }
                TokenKind::Ident(s) if s == "during" => {
                    self.bump();
                    // Lifecycle names are contextual keywords, so
                    // they arrive as plain idents.
                    let t = self.peek_token().clone();
                    let name = match &t.kind {
                        TokenKind::Ident(s) => s.clone(),
                        other => {
                            return Err(Diag::parse(
                                t.span,
                                format!(
                                    "expected a phase name after \
                                     `during`, got {:?}",
                                    other
                                ),
                            ));
                        }
                    };
                    self.bump();
                    during = Some(Ident::new(name, t.span));
                }
                TokenKind::Ident(s) if s == "avoiding" => {
                    self.bump();
                    // A group's name, or a stdlib module inline
                    // (`avoiding std::log::*`): the module is the gate
                    // itself, so naming it needs no group of its own.
                    // It stands for the implicit group of that one
                    // member, named by its spelling.
                    if matches!(self.peek_at(1), TokenKind::ColonColon) {
                        let m = self.parse_group_member()?;
                        if !m.glob || m.segments.first().map(|s| s.name.as_str()) != Some("std") {
                            return Err(Diag::parse(
                                m.span,
                                format!(
                                    "`avoiding {}`: an inline gate names a \
                                     stdlib module (`avoiding std::log::*`); \
                                     name any other set as a group \
                                     (`group gate = {{ … }};`, `avoiding gate`)",
                                    m.display()
                                ),
                            ));
                        }
                        avoiding = Some(Ident::new(m.display(), m.span));
                    } else {
                        avoiding = Some(
                            self.parse_group_operand("group name after `avoiding`")?,
                        );
                    }
                }
                _ => break,
            }
        }
        Ok(ClaimForm::ForbidReaches {
            src,
            dst,
            via_calls,
            via_bus,
            during,
            avoiding,
        })
    }

    /// `only edges SRC -> DST { publish T; subscribe T; ... }`.
    fn parse_only_edges_form(&mut self) -> Result<ClaimForm, Diag> {
        self.bump(); // `only`
        let ed_tok = self.peek_token().clone();
        match &ed_tok.kind {
            TokenKind::Ident(s) if s == "edges" => {
                self.bump();
            }
            other => {
                return Err(Diag::parse(
                    ed_tok.span,
                    format!("expected `edges` after `only`, got {:?}", other),
                ));
            }
        }
        let src = self.parse_group_operand("source group name")?;
        self.expect(TokenKind::Arrow, "->")?;
        let dst = self.parse_group_operand("target group name")?;
        self.expect(TokenKind::LBrace, "{")?;
        let mut grants = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace) {
            let t = self.peek_token().clone();
            let publish = match &t.kind {
                TokenKind::Ident(s) if s == "publish" => true,
                TokenKind::Ident(s) if s == "subscribe" => false,
                other => {
                    return Err(Diag::parse(
                        t.span,
                        format!(
                            "expected a grant (`publish <topic>;` or \
                             `subscribe <topic>;`), got {:?}. Call edges \
                             are not grantable — cross-boundary calls \
                             are always un-granted edges",
                            other
                        ),
                    ));
                }
            };
            self.bump();
            let topic = self.parse_topic_ref()?;
            let semi = self.expect(TokenKind::Semi, ";")?;
            grants.push(EdgeGrant {
                publish,
                topic,
                span: t.span.merge(semi.span),
            });
        }
        self.expect(TokenKind::RBrace, "}")?;
        Ok(ClaimForm::OnlyEdges { src, dst, grants })
    }

    /// `bound C <= N on paths from G`.
    fn parse_bound_form(&mut self) -> Result<ClaimForm, Diag> {
        self.bump(); // `bound`
        let cls_tok = self.peek_token().clone();
        let base = match &cls_tok.kind {
            TokenKind::Ident(s) => {
                let s = s.clone();
                self.bump();
                s
            }
            other => {
                return Err(Diag::parse(
                    cls_tok.span,
                    format!(
                        "expected an effect class after `bound`, got {:?}",
                        other
                    ),
                ));
            }
        };
        let class_name = self.finish_class_name(base)?;
        let class = EffectClass::from_ident(&class_name)
            .unwrap_or_else(|| {
                EffectClass::User(self.intern_effect(&class_name))
            });
        self.expect(TokenKind::LtEq, "<=")?;
        let n_tok = self.peek_token().clone();
        let TokenKind::IntLit(n) = n_tok.kind else {
            return Err(Diag::parse(
                n_tok.span,
                "expected an integer bound after `<=`",
            ));
        };
        self.bump();
        if n < 0 {
            return Err(Diag::parse(
                n_tok.span,
                "a bound must be non-negative",
            ));
        }
        self.expect_word("on")?;
        let p_tok = self.peek_token().clone();
        match &p_tok.kind {
            TokenKind::Ident(s) if s == "paths" => {
                self.bump();
            }
            other => {
                return Err(Diag::parse(
                    p_tok.span,
                    format!("expected `paths` after `on`, got {:?}", other),
                ));
            }
        }
        let f_tok = self.peek_token().clone();
        match &f_tok.kind {
            TokenKind::Ident(s) if s == "from" => {
                self.bump();
            }
            other => {
                return Err(Diag::parse(
                    f_tok.span,
                    format!("expected `from` after `paths`, got {:?}", other),
                ));
            }
        }
        let from = self.parse_group_operand("group name after `from`")?;
        Ok(ClaimForm::Bound {
            class,
            class_name,
            class_span: cls_tok.span,
            limit: n as u64,
            from,
        })
    }

    fn parse_proposition(&mut self, depth: u8) -> Result<ClaimProposition, Diag> {
        use ClaimProposition::*;
        let d = depth.checked_sub(1).ok_or_else(|| {
            Diag::parse(self.peek_token().span, "theorem nesting exceeds 64")
        })?;
        if self.at(&TokenKind::Bang) {
            self.bump();
            self.expect(TokenKind::LParen, "(")?;
            let body = self.parse_proposition(d)?;
            self.expect(TokenKind::RParen, ")")?;
            return Ok(Not(Box::new(body)));
        }
        if matches!(self.peek(), TokenKind::Ident(w) if w == "implies") && matches!(self.peek_at(1), TokenKind::LParen) {
            self.bump();
            self.bump();
            let premise = self.parse_proposition(d)?;
            self.expect(TokenKind::Comma, ",")?;
            let body = self.parse_proposition(d)?;
            self.expect(TokenKind::RParen, ")")?;
            return Ok(Implies(Box::new(premise), Box::new(body)));
        }
        if matches!(self.peek(), TokenKind::Ident(w) if w == "forall" || w == "exists")
            && matches!(self.peek_at(1), TokenKind::LParen)
        {
            let all = matches!(self.peek(), TokenKind::Ident(w) if w == "forall");
            self.bump();
            self.bump();
            let mut binders = Vec::new();
            loop {
                let name = self.expect_ident("bound variable")?;
                self.expect(TokenKind::Colon, ":")?;
                let sort = self.expect_ident("binder type")?;
                let parameter = if self.at(&TokenKind::Lt) {
                    self.bump();
                    let bound = self.expect_ident("index bound")?;
                    self.expect(TokenKind::Gt, ">")?;
                    Some(bound)
                } else {
                    None
                };
                binders.push(ClaimBinder { name, sort, parameter });
                self.expect(TokenKind::Comma, ",")?;
                if !matches!(self.peek_at(1), TokenKind::Colon) { break; }
            }
            let body = Box::new(self.parse_proposition(d)?);
            self.expect(TokenKind::RParen, ")")?;
            return Ok(if all { Forall(binders, body) } else { Exists(binders, body) });
        }
        Ok(Atom(Box::new(self.parse_expr()?)))
    }

    /// Contextual operators inside a named claim. Keep the scalar
    /// operand local to the selected function or locus.
    fn parse_proof_requirement(&mut self) -> Result<ClaimForm, Diag> {
        let mut predicate = self.expect_ident("proof predicate")?;
        self.expect(TokenKind::LParen, "(")?;
        let mut groups = Vec::new();
        let mut topics = Vec::new();
        let mut operand = None;
        let mut number = None;
        let mut formula = None;
        let mut proposition = None;
        match predicate.name.as_str() {
            "theorem" if !matches!(self.peek(), TokenKind::Ident(w) if w == "all") => {
                proposition = Some(Box::new(self.parse_proposition(64)?));
            }
            "exactly_once" => {
                for _ in 0..2 {
                    self.expect_contextual("topic")?;
                    topics.push(self.parse_topic_ref()?);
                    self.expect(TokenKind::Comma, ",")?;
                }
                operand = Some(self.expect_ident("correlation field")?);
                if matches!(self.peek(), TokenKind::Comma) {
                    self.bump();
                    self.expect_contextual("session")?;
                    predicate.name.push_str("_session");
                }
            }
            "equivalent" => {
                groups.push(self.parse_group_operand("implementation group")?);
                self.expect(TokenKind::Comma, ",")?;
                groups.push(self.parse_group_operand("reference group")?);
            }
            word => {
                self.expect_contextual("all")?;
                groups.push(self.parse_group_operand("group")?);
                if !matches!(word, "terminates" | "deadlock_free") {
                    self.expect(TokenKind::Comma, ",")?;
                    match word {
                        "ensures" | "invariant" | "preserves" => {
                            formula = Some(Box::new(self.parse_expr()?));
                        }
                        "step_bound" => {
                            let t = self.peek_token().clone();
                            match t.kind {
                                TokenKind::IntLit(n) if n > 0 => { self.bump(); number = Some(n); }
                                _ => return Err(Diag::parse(t.span, "expected a positive step bound")),
                            }
                        }
                        "deadline" => {
                            let t = self.peek_token().clone();
                            match t.kind {
                                TokenKind::IntLit(n) if n > 0 => { self.bump(); number = Some(n); }
                                _ => return Err(Diag::parse(t.span, "expected a positive nanosecond bound")),
                            }
                            self.expect_contextual("ns")?;
                            if matches!(self.peek(), TokenKind::Comma) {
                                self.bump();
                                formula = Some(Box::new(self.parse_expr()?));
                            }
                        }
                        _ => operand = Some(self.expect_ident("parameter, field, or specification name")?),
                    }
                }
            }
        }
        self.expect(TokenKind::RParen, ")")?;
        Ok(ClaimForm::Proof { predicate, groups, topics, operand, number, formula, proposition })
    }

    /// `require subscribes(some G, topic T)` /
    /// `require publishes(some G, topic T)`.
    fn parse_require_form(&mut self) -> Result<ClaimForm, Diag> {
        self.bump(); // `require`
        let pred_tok = self.peek_token().clone();
        if matches!(&pred_tok.kind, TokenKind::Ident(s) if matches!(s.as_str(),
            "ensures" | "invariant" | "preserves" | "exactly_once" | "equivalent" | "noninterference" |
            "constant_time" | "linearizable" | "refines" | "theorem" | "terminates" | "deadlock_free" | "step_bound" | "deadline")) {
            return self.parse_proof_requirement();
        }
        // F.69 (LN4): `require always(P) [invariant Q]`.
        if matches!(&pred_tok.kind, TokenKind::Ident(s) if s == "always")
            && matches!(self.peek_at(1), TokenKind::LParen)
        {
            self.bump();
            self.bump(); // `(`
            let p = self.parse_temporal_pred("require always(P)")?;
            self.expect(TokenKind::RParen, ")")?;
            let invariant = self.parse_temporal_invariant()?;
            return Ok(ClaimForm::Temporal { form: TemporalForm::Always(p), invariant });
        }
        // F.69 (LN4): `require eventually(P) under fair(G) [decreases V]
        // [invariant Q]`.
        if matches!(&pred_tok.kind, TokenKind::Ident(s) if s == "eventually")
            && matches!(self.peek_at(1), TokenKind::LParen)
        {
            self.bump();
            self.bump(); // `(`
            let pred = self.parse_temporal_pred("require eventually(P) under fair(G)")?;
            self.expect(TokenKind::RParen, ")")?;
            if !matches!(self.peek(), TokenKind::Ident(s) if s == "under") {
                return Err(Diag::parse(
                    self.peek_token().span,
                    "expected `under fair(G)` after `require eventually(P)`: progress is claimed under the fairness of a group's steps",
                ));
            }
            self.bump();
            if !matches!(self.peek(), TokenKind::Ident(s) if s == "fair") {
                return Err(Diag::parse(self.peek_token().span, "expected `fair(G)` after `under`"));
            }
            self.bump();
            self.expect(TokenKind::LParen, "(")?;
            let fair = self.parse_group_operand("group name in `fair(G)`")?;
            self.expect(TokenKind::RParen, ")")?;
            let decreases = if matches!(self.peek(), TokenKind::Ident(s) if s == "decreases") {
                self.bump();
                Some(self.parse_temporal_lin("decreases V")?)
            } else {
                None
            };
            let invariant = self.parse_temporal_invariant()?;
            return Ok(ClaimForm::Temporal { form: TemporalForm::Eventually { pred, fair, decreases }, invariant });
        }
        // F.69 (LN4): `require conserves(C) across G [invariant Q]`.
        if matches!(&pred_tok.kind, TokenKind::Ident(s) if s == "conserves")
            && matches!(self.peek_at(1), TokenKind::LParen)
        {
            self.bump();
            self.bump(); // `(`
            let count = self.parse_temporal_lin("require conserves(C) across G")?;
            self.expect(TokenKind::RParen, ")")?;
            if !matches!(self.peek(), TokenKind::Ident(s) if s == "across") {
                return Err(Diag::parse(
                    self.peek_token().span,
                    "expected `across G` after `require conserves(C)`: the group whose steps keep the count",
                ));
            }
            self.bump();
            let across = self.parse_group_operand("group name after `across`")?;
            let invariant = self.parse_temporal_invariant()?;
            return Ok(ClaimForm::Temporal { form: TemporalForm::Conserves { count, across }, invariant });
        }
        // F.69 (LN4): `require before(e₁, e₂) [invariant Q]`.
        if matches!(&pred_tok.kind, TokenKind::Ident(s) if s == "before")
            && matches!(self.peek_at(1), TokenKind::LParen)
        {
            self.bump();
            self.bump(); // `(`
            let a = self.parse_temporal_event("require before(e₁, e₂)")?;
            self.expect(TokenKind::Comma, "`,` and the second event of `require before(e₁, e₂)`")?;
            let b = self.parse_temporal_event("require before(e₁, e₂)")?;
            self.expect(TokenKind::RParen, ")")?;
            let invariant = self.parse_temporal_invariant()?;
            return Ok(ClaimForm::Temporal { form: TemporalForm::Before(a, b), invariant });
        }
        if matches!(&pred_tok.kind, TokenKind::Ident(s) if s == "separate_domains")
        {
            self.bump();
            self.expect(TokenKind::LParen, "(")?;
            let group = |parser: &mut Self| -> Result<Ident, Diag> {
                let q = parser.peek_token().clone();
                if !matches!(&q.kind, TokenKind::Ident(s) if s == "all") {
                    return Err(Diag::parse(
                        q.span,
                        "expected `all` before each group in \
                         `require separate_domains(all A, all B)`",
                    ));
                }
                parser.bump();
                parser.parse_group_operand("group name")
            };
            let left = group(self)?;
            self.expect(TokenKind::Comma, ",")?;
            let right = group(self)?;
            self.expect(TokenKind::RParen, ")")?;
            return Ok(ClaimForm::RequireSeparateDomains { left, right });
        }
        // GH #436: `require sealed(all G);` — a universal over the
        // group's members rather than an existential over endpoints,
        // so it parses its own shape.
        if matches!(&pred_tok.kind, TokenKind::Ident(s) if s == "sealed") {
            self.bump();
            self.expect(TokenKind::LParen, "(")?;
            let q = self.peek_token().clone();
            match &q.kind {
                TokenKind::Ident(s) if s == "all" => {
                    self.bump();
                }
                other => {
                    return Err(Diag::parse(
                        q.span,
                        format!(
                            "expected `all` before the group in `require \
                             sealed(all G)` — it is a universal over the \
                             group's members, not an existential over \
                             endpoints like `require subscribes(some G, \
                             …)`. Got {:?}",
                            other
                        ),
                    ));
                }
            }
            let group = self.parse_group_operand("group name")?;
            self.expect(TokenKind::RParen, ")")?;
            return Ok(ClaimForm::RequireSealed { group });
        }
        // F.69 (GH #2227): `require listens(all G, loopback);` — a
        // universal over the listeners the group's members bind, so it
        // takes `all` as `require sealed` does, and an address class
        // after the group.
        if matches!(&pred_tok.kind, TokenKind::Ident(s) if s == "listens") {
            self.bump();
            self.expect(TokenKind::LParen, "(")?;
            let q = self.peek_token().clone();
            match &q.kind {
                TokenKind::Ident(s) if s == "all" => {
                    self.bump();
                }
                other => {
                    return Err(Diag::parse(
                        q.span,
                        format!(
                            "expected `all` before the group in `require \
                             listens(all G, loopback)` — it is a universal \
                             over the listeners the group's members bind, \
                             not an existential like `require \
                             subscribes(some G, …)`. Got {:?}",
                            other
                        ),
                    ));
                }
            }
            let group = self.parse_group_operand("group name")?;
            self.expect(TokenKind::Comma, "`,` and an address class after the group in `require listens(all G, loopback)`")?;
            let c_tok = self.peek_token().clone();
            let class = match &c_tok.kind {
                TokenKind::Ident(s) if s == LISTEN_CLASS_LOOPBACK => {
                    self.bump();
                    Ident::new(s.clone(), c_tok.span)
                }
                other => {
                    return Err(Diag::parse(
                        c_tok.span,
                        format!(
                            "expected an address class after the group in \
                             `require listens(all G, …)`: `loopback` \
                             (127.0.0.0/8, ::1, localhost, or a Unix \
                             socket path) is the one there is. Got {:?}",
                            other
                        ),
                    ));
                }
            };
            self.expect(TokenKind::RParen, ")")?;
            return Ok(ClaimForm::RequireListens { group, class });
        }
        // GH #436: `require attributed(all syscall);`
        if matches!(&pred_tok.kind, TokenKind::Ident(s) if s == "attributed")
        {
            self.bump();
            self.expect(TokenKind::LParen, "(")?;
            let q = self.peek_token().clone();
            match &q.kind {
                TokenKind::Ident(s) if s == "all" => {
                    self.bump();
                }
                other => {
                    return Err(Diag::parse(
                        q.span,
                        format!(
                            "expected `all` before the effect class in \
                             `require attributed(all syscall)` — it is a \
                             universal over every site in the closed \
                             world. Got {:?}",
                            other
                        ),
                    ));
                }
            }
            let class_name = self.expect_ident("effect class name")?;
            self.expect(TokenKind::RParen, ")")?;
            return Ok(ClaimForm::RequireAttributed { class_name });
        }
        // `require no_silent_loss(topic T);` / `(all G);` — the route
        // loss policy. One predicate, two scopes: a single named
        // route, or every route a group's members publish or
        // subscribe.
        if matches!(&pred_tok.kind, TokenKind::Ident(s) if s == "no_silent_loss")
        {
            self.bump();
            self.expect(TokenKind::LParen, "(")?;
            let q = self.peek_token().clone();
            match &q.kind {
                TokenKind::Ident(s) if s == "all" => {
                    self.bump();
                    let group = self.parse_group_operand("group name")?;
                    self.expect(TokenKind::RParen, ")")?;
                    return Ok(ClaimForm::RequireNoSilentLossGroup { group });
                }
                TokenKind::Ident(s) if s == "topic" => {
                    self.bump();
                    let topic = self.parse_topic_ref()?;
                    self.expect(TokenKind::RParen, ")")?;
                    return Ok(ClaimForm::RequireNoSilentLossTopic { topic });
                }
                other => {
                    return Err(Diag::parse(
                        q.span,
                        format!(
                            "expected `topic T` or `all G` in \
                             `require no_silent_loss(…)` — one named \
                             route, or every route a group's members \
                             publish or subscribe. Got {:?}",
                            other
                        ),
                    ));
                }
            }
        }
        let publishers = match &pred_tok.kind {
            TokenKind::Ident(s) if s == "subscribes" => false,
            TokenKind::Ident(s) if s == "publishes" => true,
            other => {
                return Err(Diag::parse(
                    pred_tok.span,
                    format!(
                        "expected `subscribes`, `publishes`, \
                         `sealed`, `listens`, `attributed`, \
                         `no_silent_loss`, or `separate_domains` after \
                         `require`, got {:?}",
                        other
                    ),
                ));
            }
        };
        self.bump();
        self.expect(TokenKind::LParen, "(")?;
        let s_tok = self.peek_token().clone();
        match &s_tok.kind {
            TokenKind::Ident(s) if s == "some" => {
                self.bump();
            }
            other => {
                return Err(Diag::parse(
                    s_tok.span,
                    format!("expected `some` before the group, got {:?}", other),
                ));
            }
        }
        let group = self.parse_group_operand("group name")?;
        self.expect(TokenKind::Comma, ",")?;
        self.expect_contextual("topic")?;
        let topic = self.parse_topic_ref()?;
        self.expect(TokenKind::RParen, ")")?;
        Ok(ClaimForm::Require {
            publishers,
            group,
            topic,
        })
    }

    /// `cover topic in seed(a): subscribed_by(some G)`.
    fn parse_cover_form(&mut self) -> Result<ClaimForm, Diag> {
        self.bump(); // `cover`
        if matches!(&self.peek_token().kind, TokenKind::Ident(s) if s == "keys") {
            return self.parse_route_coverage_form();
        }
        self.expect_contextual("topic")?;
        self.expect(TokenKind::In, "in")?;
        self.expect_contextual("seed")?;
        self.expect(TokenKind::LParen, "(")?;
        let alias = self.expect_ident("import alias inside `seed(...)`")?;
        self.expect(TokenKind::RParen, ")")?;
        self.expect(TokenKind::Colon, ":")?;
        self.expect_contextual("subscribed_by")?;
        self.expect(TokenKind::LParen, "(")?;
        let s_tok = self.peek_token().clone();
        match &s_tok.kind {
            TokenKind::Ident(s) if s == "some" => {
                self.bump();
            }
            other => {
                return Err(Diag::parse(
                    s_tok.span,
                    format!("expected `some` before the group, got {:?}", other),
                ));
            }
        }
        let group = self.parse_group_operand("group name")?;
        self.expect(TokenKind::RParen, ")")?;
        Ok(ClaimForm::Cover { alias, group })
    }

    /// `cover keys(topic T [in LO..=HI]): delivered_to(exactly_one G)`
    /// — the `cover` keyword already consumed.
    fn parse_route_coverage_form(&mut self) -> Result<ClaimForm, Diag> {
        self.bump(); // `keys`
        self.expect(TokenKind::LParen, "(")?;
        self.expect_contextual("topic")?;
        let topic = self.parse_topic_ref()?;
        let range = if self.eat(&TokenKind::In) {
            let lo = self.parse_claim_signed_int()?;
            self.expect(TokenKind::DotDotEq, "..=")?;
            let hi_tok = self.peek_token().clone();
            let hi = self.parse_claim_signed_int()?;
            if hi < lo {
                return Err(Diag::parse(
                    hi_tok.span,
                    format!(
                        "the key interval `{}..={}` is empty — an empty \
                         permitted set would hold vacuously",
                        lo, hi
                    ),
                ));
            }
            Some((lo, hi))
        } else {
            None
        };
        self.expect(TokenKind::RParen, ")")?;
        self.expect(TokenKind::Colon, ":")?;
        self.expect_contextual("delivered_to")?;
        self.expect(TokenKind::LParen, "(")?;
        self.expect_contextual("exactly_one")?;
        let group = self.parse_group_operand("group name")?;
        self.expect(TokenKind::RParen, ")")?;
        Ok(ClaimForm::RouteCoverage { topic, range, group })
    }

    /// An integer literal with an optional leading `-`.
    fn parse_claim_signed_int(&mut self) -> Result<i64, Diag> {
        let neg = self.eat(&TokenKind::Minus);
        let tok = self.peek_token().clone();
        let TokenKind::IntLit(n) = tok.kind else {
            return Err(Diag::parse(
                tok.span,
                "expected an integer key bound",
            ));
        };
        self.bump();
        Ok(if neg { n.wrapping_neg() } else { n })
    }

    /// `count publishers(topic T) == N` (`<=`, `>=`); also
    /// `count subscribers(topic T) ...`.
    fn parse_count_form(&mut self) -> Result<ClaimForm, Diag> {
        self.bump(); // `count`
        let pred_tok = self.peek_token().clone();
        let publishers = match &pred_tok.kind {
            TokenKind::Ident(s) if s == "publishers" => true,
            TokenKind::Ident(s) if s == "subscribers" => false,
            other => {
                return Err(Diag::parse(
                    pred_tok.span,
                    format!(
                        "expected `publishers` or `subscribers` after \
                         `count`, got {:?}",
                        other
                    ),
                ));
            }
        };
        self.bump();
        self.expect(TokenKind::LParen, "(")?;
        self.expect_contextual("topic")?;
        let topic = self.parse_topic_ref()?;
        self.expect(TokenKind::RParen, ")")?;
        let cmp_tok = self.peek_token().clone();
        let cmp = match &cmp_tok.kind {
            TokenKind::EqEq => CountCmp::Eq,
            TokenKind::LtEq => CountCmp::Le,
            TokenKind::GtEq => CountCmp::Ge,
            other => {
                return Err(Diag::parse(
                    cmp_tok.span,
                    format!(
                        "expected `==`, `<=` or `>=` after the count \
                         set, got {:?}",
                        other
                    ),
                ));
            }
        };
        self.bump();
        let n_tok = self.peek_token().clone();
        let TokenKind::IntLit(n) = n_tok.kind else {
            return Err(Diag::parse(
                n_tok.span,
                "expected an integer after the comparison",
            ));
        };
        self.bump();
        if n < 0 {
            return Err(Diag::parse(
                n_tok.span,
                "a count must be non-negative",
            ));
        }
        Ok(ClaimForm::Count {
            publishers,
            topic,
            cmp,
            n: n as u64,
        })
    }

    /// Expect a specific contextual (Ident-lexed) keyword.
    fn expect_contextual(&mut self, word: &str) -> Result<(), Diag> {
        let t = self.peek_token().clone();
        match &t.kind {
            TokenKind::Ident(s) if s == word => {
                self.bump();
                Ok(())
            }
            other => Err(Diag::parse(
                t.span,
                format!("expected `{}`, got {:?}", word, other),
            )),
        }
    }

    /// A topic reference: `T` or `alias::T`.
    /// F.69 (LN4): `invariant Q` after a temporal claim's operands, when
    /// it is there.
    fn parse_temporal_invariant(&mut self) -> Result<Option<TPred>, Diag> {
        if !matches!(self.peek(), TokenKind::Ident(s) if s == "invariant") {
            return Ok(None);
        }
        self.bump();
        Ok(Some(self.parse_temporal_pred("invariant Q")?))
    }

    /// F.69 (LN4): a predicate over the counts — atoms `L ⋈ R` joined by
    /// `and`, `⋈` one of `<=`, `<`, `>=`, `>`, `==`.
    fn parse_temporal_pred(&mut self, form: &str) -> Result<TPred, Diag> {
        let start = self.peek_token().span;
        let mut atoms = Vec::new();
        loop {
            let lhs = self.parse_temporal_lin(form)?;
            let cmp_tok = self.peek_token().clone();
            let cmp = match cmp_tok.kind {
                TokenKind::LtEq => TCmp::Le,
                TokenKind::Lt => TCmp::Lt,
                TokenKind::GtEq => TCmp::Ge,
                TokenKind::Gt => TCmp::Gt,
                TokenKind::EqEq => TCmp::Eq,
                ref other => {
                    return Err(Diag::parse(
                        cmp_tok.span,
                        format!(
                            "expected a comparison (`<=`, `<`, `>=`, `>`, `==`) after `{}` in `{form}`, got {:?}",
                            lhs.display(),
                            other
                        ),
                    ));
                }
            };
            self.bump();
            let rhs = self.parse_temporal_lin(form)?;
            let span = lhs.span.merge(rhs.span);
            atoms.push(TAtom { lhs, cmp, rhs, span });
            if matches!(self.peek(), TokenKind::Ident(s) if s == "and") {
                self.bump();
                continue;
            }
            break;
        }
        let end = atoms.last().map_or(start, |a| a.span);
        Ok(TPred { atoms, span: start.merge(end) })
    }

    /// F.69 (LN4): `[c *] count {(+|-) [c *] count | (+|-) INT}` — a
    /// linear expression over the counts with integer coefficients.
    fn parse_temporal_lin(&mut self, form: &str) -> Result<TLin, Diag> {
        let start = self.peek_token().span;
        let mut end;
        // Folded in 128 bits, then held to `i64`: exact wherever the
        // result is representable, and past it pinned to `i64`'s end,
        // which the checker's range refuses — a sum never wraps.
        let mut terms: Vec<(i64, TCount)> = Vec::new();
        let mut konst: i128 = 0;
        let mut sign: i128 = 1;
        let pin = |x: i128| x.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64;
        if self.eat(&TokenKind::Minus) {
            sign = -1;
        }
        loop {
            let tok = self.peek_token().clone();
            match tok.kind {
                TokenKind::IntLit(n) => {
                    self.bump();
                    end = tok.span;
                    if self.eat(&TokenKind::Star) {
                        let c = self.parse_temporal_count(form, false)?;
                        end = c.span;
                        terms.push((pin(sign * i128::from(n)), c));
                    } else {
                        konst = konst.saturating_add(sign * i128::from(n));
                    }
                }
                TokenKind::Ident(_) => {
                    let c = self.parse_temporal_count(form, false)?;
                    end = c.span;
                    terms.push((pin(sign), c));
                }
                ref other => {
                    return Err(Diag::parse(
                        tok.span,
                        format!(
                            "expected a count (`published(topic T)`, `pending(topic T [at G])`, \
                             `delivered(topic T [at G])`, `sending(topic T [at G])`, `born(G)`, `ran(G)`, \
                             `ended(G)`) or an integer in `{form}`, got {:?}",
                            other
                        ),
                    ));
                }
            }
            if self.eat(&TokenKind::Plus) {
                sign = 1;
            } else if self.eat(&TokenKind::Minus) {
                sign = -1;
            } else {
                break;
            }
        }
        Ok(TLin { terms, konst: pin(konst), span: start.merge(end) })
    }

    /// F.69 (LN4): an event — `birth(G)`, `publish(topic T)`,
    /// `deliver(topic T [at G])`, `run(G)`, `teardown(G)` — the count of
    /// its occurrences.
    fn parse_temporal_event(&mut self, form: &str) -> Result<TCount, Diag> {
        self.parse_temporal_count(form, true)
    }

    fn parse_temporal_count(&mut self, form: &str, event: bool) -> Result<TCount, Diag> {
        let tok = self.peek_token().clone();
        let word = match &tok.kind {
            TokenKind::Ident(s) => s.clone(),
            // `run` lexes as a name; nothing else here is a keyword.
            other => {
                return Err(Diag::parse(tok.span, format!("expected {} in `{form}`, got {:?}", if event { "an event" } else { "a count" }, other)));
            }
        };
        let kind = if event {
            match word.as_str() {
                "birth" => TCountKind::Born,
                "publish" => TCountKind::Published,
                "deliver" => TCountKind::Delivered,
                "run" => TCountKind::Ran,
                "teardown" => TCountKind::Ended,
                _ => {
                    return Err(Diag::parse(
                        tok.span,
                        format!(
                            "expected an event in `{form}` — `birth(G)`, `publish(topic T)`, \
                             `deliver(topic T [at G])`, `run(G)` or `teardown(G)` — got `{word}`"
                        ),
                    ));
                }
            }
        } else {
            match word.as_str() {
                "published" => TCountKind::Published,
                "pending" => TCountKind::Pending,
                "delivered" => TCountKind::Delivered,
                "sending" => TCountKind::Sending,
                "tokens" => TCountKind::Tokens,
                "born" => TCountKind::Born,
                "ran" => TCountKind::Ran,
                "ended" => TCountKind::Ended,
                _ => {
                    return Err(Diag::parse(
                        tok.span,
                        format!(
                            "expected a count in `{form}` — `published(topic T)`, `pending(topic T [at G])`, \
                             `delivered(topic T [at G])`, `sending(topic T [at G])`, `tokens(topic T [at G])`, \
                             `born(G)`, `ran(G)` or `ended(G)` — got `{word}`"
                        ),
                    ));
                }
            }
        };
        self.bump();
        self.expect(TokenKind::LParen, "(")?;
        let (topic, group) = if kind.takes_topic() {
            if !matches!(self.peek(), TokenKind::Ident(s) if s == "topic") {
                return Err(Diag::parse(
                    self.peek_token().span,
                    format!("expected `topic` and a topic in `{word}(topic T)`"),
                ));
            }
            self.bump();
            let t = self.parse_topic_ref()?;
            let g = if matches!(self.peek(), TokenKind::Ident(s) if s == "at") {
                if kind == TCountKind::Published {
                    return Err(Diag::parse(
                        self.peek_token().span,
                        format!("`{word}(topic T)` counts every send of the topic; `at G` belongs to `pending`, `delivered`, `sending` and `tokens`"),
                    ));
                }
                self.bump();
                Some(self.parse_group_operand("group name after `at`")?)
            } else {
                None
            };
            (Some(t), g)
        } else {
            (None, Some(self.parse_group_operand(&format!("group name in `{word}(G)`"))?))
        };
        let close = self.expect(TokenKind::RParen, ")")?;
        Ok(TCount { kind, event, topic, group, span: tok.span.merge(close.span) })
    }

    fn parse_topic_ref(&mut self) -> Result<TopicRef, Diag> {
        let head = self.expect_ident("topic name")?;
        let mut segments = vec![head.clone()];
        let mut end = head.span;
        while self.eat(&TokenKind::ColonColon) {
            let seg = self.expect_ident("topic path segment after `::`")?;
            end = seg.span;
            segments.push(seg);
        }
        Ok(TopicRef {
            segments,
            span: head.span.merge(end),
        })
    }

    /// `IDENT` (a declared group name) or `effects(<class>)`.
    fn parse_claim_set(&mut self) -> Result<ClaimSet, Diag> {
        if matches!(self.peek(), TokenKind::Ident(s) if s == "effects")
            && matches!(self.peek_at(1), TokenKind::LParen)
        {
            let kw_tok = self.peek_token().clone();
            self.bump(); // `effects`
            self.bump(); // `(`
            let cls = self.expect_ident("effect class name")?;
            // #382 phase 3: instantiations — `effects(knowledge(delta))`
            // / `effects(knowledge(*))`.
            let full = self.finish_class_name(cls.name.clone())?;
            let close = self.expect(TokenKind::RParen, ")")?;
            let class = EffectClass::from_ident(&full)
                .unwrap_or_else(|| {
                    EffectClass::User(self.intern_effect(&full))
                });
            return Ok(ClaimSet::Effects {
                class,
                name: full,
                span: kw_tok.span.merge(close.span),
            });
        }
        let name = self.parse_group_operand(
            "group name or `effects(<class>)` in claim position",
        )?;
        Ok(ClaimSet::Group(name))
    }

    fn parse_capability(&mut self) -> Result<Capability, Diag> {
        let head = self.expect_ident("capability name segment")?;
        let mut segments = vec![head.clone()];
        let mut end_span = head.span;
        while self.eat(&TokenKind::Dot) {
            let seg = self.expect_ident("capability path segment after `.`")?;
            end_span = seg.span;
            segments.push(seg);
        }
        Ok(Capability {
            segments,
            span: head.span.merge(end_span),
        })
    }

    /// `topic Foo { payload: T; }` — Phase 1 carries only the
    /// payload type. Later phases extend with `transport:`,
    /// `bindings`, etc. Parser keeps the body shape open-ended:
    /// any `key: <expr-or-type>;` line is recognized; unknown
    /// keys are rejected by typecheck. Per-field validation
    /// (payload required, payload exactly once, etc.) lives
    /// downstream so the parser stays simple.
    fn parse_topic_decl(&mut self) -> Result<TopicDecl, Diag> {
        // `topic` is a contextual keyword — consumed here as
        // `Ident("topic")`, not `TokenKind::Topic`. See the
        // dispatch in `parse_top_decl`.
        let kw_tok = self.peek_token().clone();
        let kw = match &kw_tok.kind {
            TokenKind::Ident(s) if s == "topic" => {
                self.bump();
                kw_tok
            }
            _ => {
                return Err(Diag::parse(
                    kw_tok.span,
                    "expected `topic`",
                ));
            }
        };
        let name = self.expect_ident("topic name")?;
        // Optional declarative parent: `topic Login : Events { ... }`.
        let parent = if self.eat(&TokenKind::Colon) {
            Some(self.expect_ident("parent topic name")?)
        } else {
            None
        };
        self.expect(TokenKind::LBrace, "{")?;
        let mut payload: Option<TypeExpr> = None;
        let mut subject: Option<String> = None;
        let mut keyed_by: Option<Ident> = None;
        let mut on_unmatched: Option<UnmatchedPolicy> = None;
        let mut bounded: Option<(i64, Span)> = None;
        let mut on_full_fail: Option<Span> = None;
        while !matches!(self.peek(), TokenKind::RBrace) {
            let field_name = self.expect_ident("topic field name")?;
            match field_name.name.as_str() {
                "payload" => {
                    self.expect(TokenKind::Colon, ":")?;
                    let ty = self.parse_type_expr()?;
                    if payload.is_some() {
                        return Err(Diag::parse(
                            field_name.span,
                            "duplicate `payload:` in topic declaration",
                        ));
                    }
                    payload = Some(ty);
                }
                "subject" => {
                    self.expect(TokenKind::Colon, ":")?;
                    let tok = self.peek_token().clone();
                    let s = match tok.kind {
                        TokenKind::StringLit(s) => {
                            self.bump();
                            s
                        }
                        _ => {
                            return Err(Diag::parse(
                                tok.span,
                                "topic `subject:` must be a string literal",
                            ));
                        }
                    };
                    if subject.is_some() {
                        return Err(Diag::parse(
                            field_name.span,
                            "duplicate `subject:` in topic declaration",
                        ));
                    }
                    subject = Some(s);
                }
                "keyed_by" => {
                    // `keyed_by FIELD;` — no colon (reads more
                    // naturally as a directive). Picks the routing-
                    // key field on the topic's payload type.
                    let field = self.expect_ident("keyed_by field name")?;
                    if keyed_by.is_some() {
                        return Err(Diag::parse(
                            field_name.span,
                            "duplicate `keyed_by` in topic declaration",
                        ));
                    }
                    keyed_by = Some(field);
                }
                "on_unmatched" => {
                    self.expect(TokenKind::Colon, ":")?;
                    let policy_ident = self
                        .expect_ident("on_unmatched policy")?;
                    let policy = match policy_ident.name.as_str() {
                        "swallow" => UnmatchedPolicy::Swallow,
                        "fail" => UnmatchedPolicy::Fail,
                        "fallback" => UnmatchedPolicy::Fallback,
                        other => {
                            return Err(Diag::parse(
                                policy_ident.span,
                                format!(
                                    "unknown on_unmatched policy `{}` \
                                     (expected `swallow`, `fail`, or \
                                     `fallback`)",
                                    other
                                ),
                            ));
                        }
                    };
                    if on_unmatched.is_some() {
                        return Err(Diag::parse(
                            field_name.span,
                            "duplicate `on_unmatched:` in topic declaration",
                        ));
                    }
                    on_unmatched = Some(policy);
                }
                // GH #255 phase 2: `bounded(N);`
                "bounded" => {
                    self.expect(TokenKind::LParen, "(")?;
                    let tok = self.peek_token().clone();
                    let n = match tok.kind {
                        TokenKind::IntLit(v) if v > 0 => {
                            self.bump();
                            v
                        }
                        _ => {
                            return Err(Diag::parse(
                                tok.span,
                                "topic `bounded(N)` takes a positive \
                                 integer capacity",
                            ));
                        }
                    };
                    let close_p = self.expect(TokenKind::RParen, ")")?;
                    if bounded.is_some() {
                        return Err(Diag::parse(
                            field_name.span,
                            "duplicate `bounded(...)` in topic declaration",
                        ));
                    }
                    bounded = Some((n, field_name.span.merge(close_p.span)));
                }
                // GH #255 phase 2: `on_full: fail;`
                "on_full" => {
                    self.expect(TokenKind::Colon, ":")?;
                    let policy_ident =
                        self.expect_ident("on_full policy")?;
                    if policy_ident.name != "fail" {
                        return Err(Diag::parse(
                            policy_ident.span,
                            format!(
                                "unknown on_full policy `{}` (v1 has \
                                 exactly one topic-level policy: `fail`; \
                                 consumer-side shedding is declared on \
                                 the subscribe: `bounded(N, drop_old)`)",
                                policy_ident.name
                            ),
                        ));
                    }
                    if on_full_fail.is_some() {
                        return Err(Diag::parse(
                            field_name.span,
                            "duplicate `on_full:` in topic declaration",
                        ));
                    }
                    on_full_fail =
                        Some(field_name.span.merge(policy_ident.span));
                }
                other => {
                    return Err(Diag::parse(
                        field_name.span,
                        format!(
                            "unknown topic field `{}` (recognized: \
                             `payload:`, `subject:`, `keyed_by`, \
                             `on_unmatched:`, `bounded(...)`, \
                             `on_full:`)",
                            other
                        ),
                    ));
                }
            }
            self.expect(TokenKind::Semi, ";")?;
        }
        let close = self.expect(TokenKind::RBrace, "}")?;
        let payload = payload.ok_or_else(|| {
            Diag::parse(
                name.span,
                "topic declaration missing required `payload: T;` field",
            )
        })?;
        Ok(TopicDecl {
            doc: crate::ast::Doc::NONE,
            display: None,
            name,
            parent,
            payload,
            subject,
            keyed_by,
            on_unmatched,
            bounded,
            on_full_fail,
            span: kw.span.merge(close.span),
            id: NodeId::NONE,
        })
    }

    /// shm-ring-interop Proposal B: `ring_layout Name { ... }`. Members
    /// are keyword-led, `;`-terminated. Parsed loosely (idents + ints);
    /// the layout contract is enforced in hale-types::check.
    fn parse_ring_layout_decl(&mut self) -> Result<RingLayoutDecl, Diag> {
        let kw_tok = self.peek_token().clone();
        match &kw_tok.kind {
            TokenKind::Ident(s) if s == "ring_layout" => {
                self.bump();
            }
            _ => return Err(Diag::parse(kw_tok.span, "expected `ring_layout`")),
        }
        let name = self.expect_ident("ring_layout name")?;
        self.expect(TokenKind::LBrace, "{")?;

        let mut magic: Option<i64> = None;
        let mut data_at: Option<i64> = None;
        let mut scalars: Vec<RingScalarField> = Vec::new();
        let mut cursors: Vec<RingCursorBlock> = Vec::new();
        let mut framing: Option<RingFramingBlock> = None;
        let mut overflow: Option<Ident> = None;

        while !matches!(self.peek(), TokenKind::RBrace) {
            let member = self.expect_ring_word("ring_layout member")?;
            match member.name.as_str() {
                "magic" => {
                    magic = Some(self.expect_int_lit("magic")?);
                    self.expect(TokenKind::Semi, ";")?;
                }
                "data_at" => {
                    data_at = Some(self.expect_int_lit("data_at")?);
                    self.expect(TokenKind::Semi, ";")?;
                }
                "overflow" => {
                    overflow = Some(self.expect_ring_word("overflow kind")?);
                    self.expect(TokenKind::Semi, ";")?;
                }
                "cursor" => {
                    // Optional name before the block: `cursor published {`.
                    let cname = if matches!(self.peek(), TokenKind::Ident(_)) {
                        Some(self.expect_ident("cursor name")?)
                    } else {
                        None
                    };
                    let attrs = self.parse_ring_attr_block()?;
                    cursors.push(RingCursorBlock {
                        name: cname,
                        attrs,
                        span: member.span,
                    });
                }
                "framing" => {
                    let kind = self.expect_ring_word("framing kind")?;
                    let attrs = self.parse_ring_attr_block()?;
                    framing = Some(RingFramingBlock {
                        kind,
                        attrs,
                        span: member.span,
                    });
                }
                _ => {
                    // Scalar field: `name [expect] at OFF : repr ;`.
                    let fspan = member.span;
                    let expect = if matches!(self.peek(), TokenKind::IntLit(_)) {
                        Some(self.expect_int_lit("expected value")?)
                    } else {
                        None
                    };
                    let at_kw = self.expect_ident("`at`")?;
                    if at_kw.name != "at" {
                        return Err(Diag::parse(
                            at_kw.span,
                            "expected `at` in ring_layout scalar field \
                             (`name [expect] at OFF : repr;`)",
                        ));
                    }
                    let at = self.expect_int_lit("field offset")?;
                    self.expect(TokenKind::Colon, ":")?;
                    let repr = self.expect_ring_word("field repr (e.g. `u32`)")?;
                    self.expect(TokenKind::Semi, ";")?;
                    scalars.push(RingScalarField {
                        name: member,
                        expect,
                        at,
                        repr,
                        span: fspan,
                    });
                }
            }
        }
        let close = self.expect(TokenKind::RBrace, "}")?;
        Ok(RingLayoutDecl {
            name,
            magic,
            data_at,
            scalars,
            cursors,
            framing,
            overflow,
            span: kw_tok.span.merge(close.span),
        })
    }

    /// Parse a `{ key value; ... }` attribute block for a
    /// `cursor`/`framing` member. Values are bare idents or ints.
    fn parse_ring_attr_block(&mut self) -> Result<Vec<RingAttr>, Diag> {
        self.expect(TokenKind::LBrace, "{")?;
        let mut attrs: Vec<RingAttr> = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace) {
            let key = self.expect_ring_word("attribute name")?;
            let kspan = key.span;
            let value = match self.peek().clone() {
                TokenKind::IntLit(n) => {
                    self.bump();
                    RingAttrValue::Int(n)
                }
                _ => {
                    // ident or keyword-as-word; expect_ring_word
                    // errors if it's neither.
                    RingAttrValue::Ident(self.expect_ring_word("attribute value")?)
                }
            };
            self.expect(TokenKind::Semi, ";")?;
            attrs.push(RingAttr { key, value, span: kspan });
        }
        self.expect(TokenKind::RBrace, "}")?;
        Ok(attrs)
    }

    /// A bare "word" in a ring_layout — an identifier OR any keyword
    /// token used as a layout token. Several layout words collide with
    /// language keywords (`release` ordering, `fail` overflow policy,
    /// etc.); the layout grammar is unambiguous, so admit them.
    fn expect_ring_word(&mut self, what: &str) -> Result<Ident, Diag> {
        if let Some(name) = try_member_keyword_as_name(self.peek()) {
            let span = self.peek_token().span;
            self.bump();
            return Ok(Ident::new(name, span));
        }
        self.expect_ident(what)
    }

    fn expect_int_lit(&mut self, what: &str) -> Result<i64, Diag> {
        let tok = self.peek_token().clone();
        match self.peek() {
            TokenKind::IntLit(n) => {
                let v = *n;
                self.bump();
                Ok(v)
            }
            other => Err(Diag::parse(
                tok.span,
                format!("expected integer literal for {}, got {:?}", what, other),
            )),
        }
    }

    /// v1.x-FORM-1: `@form(<name>, <args>...)`.
    ///
    /// The `form` keyword is contextual — recognized only after
    /// `@` in annotation-prefix position. Outside that position
    /// it lexes as ordinary Ident.
    fn parse_form_annotation(&mut self) -> Result<FormAnnotation, Diag> {
        let at = self.expect(TokenKind::At, "@")?;
        let next = self.peek_token().clone();
        let is_form = matches!(&next.kind, TokenKind::Ident(s) if s == "form");
        if !is_form {
            return Err(Diag::parse(
                next.span,
                "expected `form` or `ffi` after `@` (recognized annotation prefixes)",
            ));
        }
        self.bump();
        self.expect(TokenKind::LParen, "(")?;
        let form_name = self.expect_ident("form name")?;
        let mut args = Vec::new();
        while self.eat(&TokenKind::Comma) {
            let arg_name = self.expect_ident("form argument name")?;
            self.expect(TokenKind::Eq, "=")?;
            let value = self.parse_expr()?;
            let span = arg_name.span.merge(value.span());
            args.push(FormArg {
                name: arg_name,
                value,
                span,
            });
        }
        let close = self.expect(TokenKind::RParen, ")")?;
        Ok(FormAnnotation {
            name: form_name,
            args,
            span: at.span.merge(close.span),
        })
    }

    /// F.32-2 v0.2 (2026-05-25): `@locality(L1|L2|L3|any)` on a
    /// locus declaration. The tier name is a contextual ident —
    /// accepted only inside this annotation.
    ///
    /// Grammar: `'@' 'locality' '(' ('L1'|'L2'|'L3'|'any') ')'`.
    fn parse_locality_annotation(
        &mut self,
    ) -> Result<LocalityAnnotation, Diag> {
        let at = self.expect(TokenKind::At, "@")?;
        let next = self.peek_token().clone();
        let is_locality = matches!(
            &next.kind,
            TokenKind::Ident(s) if s == "locality"
        );
        if !is_locality {
            return Err(Diag::parse(
                next.span,
                "expected `locality` after `@`",
            ));
        }
        self.bump();
        self.expect(TokenKind::LParen, "(")?;
        let tier_tok = self.peek_token().clone();
        let tier = match &tier_tok.kind {
            TokenKind::Ident(s) => match s.as_str() {
                "L1" | "l1" => LocalityTier::L1,
                "L2" | "l2" => LocalityTier::L2,
                "L3" | "l3" => LocalityTier::L3,
                "any" | "Any" => LocalityTier::Any,
                _ => {
                    return Err(Diag::parse(
                        tier_tok.span,
                        format!(
                            "unknown locality tier `{}`; expected one of \
                             `L1` / `L2` / `L3` / `any`",
                            s,
                        ),
                    ));
                }
            },
            _ => {
                return Err(Diag::parse(
                    tier_tok.span,
                    "expected locality tier identifier (L1 / L2 / L3 / any)",
                ));
            }
        };
        self.bump();
        let close = self.expect(TokenKind::RParen, ")")?;
        Ok(LocalityAnnotation {
            tier,
            span: at.span.merge(close.span),
        })
    }

    /// #265 (2026-07-29): is this ident one of the categoric effect
    /// assertions? They are bare `@`-flags before a `fn`, stackable
    /// with each other and with `@hot` / `@budget(...)`.
    fn effect_assert_for(name: &str) -> Option<EffectAssert> {
        // GH #265: the `@no_*` family is documented SUGAR over
        // `@effects(none: {...})` — desugared here so the checker has
        // exactly one shape to interpret. `@deterministic` is the
        // named bundle (no clock, no entropy, no environment).
        if name == "no_panic" {
            return Some(EffectAssert::NoPanic);
        }
        let classes = match name {
            "no_recursion" => vec![EffectClass::Recursion],
            "no_ffi" => vec![EffectClass::Ffi],
            "no_block" => vec![EffectClass::Block],
            "no_syscall" => vec![EffectClass::Syscall],
            "no_publish" => vec![EffectClass::Publish],
            "no_spawn" => vec![EffectClass::Spawn],
            "deterministic" => vec![
                EffectClass::Time,
                EffectClass::Entropy,
                EffectClass::Env,
            ],
            _ => return None,
        };
        Some(EffectAssert::Forbid(classes))
    }

    /// Is this the general `@effects(...)` form?
    fn is_effects_form(name: &str) -> bool {
        name == "effects"
    }

    /// GH #265: `@effects(none: {a, b})` / `@effects(publish: {A, B})`.
    /// The general surface the `@no_*` flags are sugar for.
    /// As `parse_effects_annotation`, but also returns a
    /// `depends:` clause (RFC #330) when present. Locus-level only.
    fn parse_effects_annotation_inner(
        &mut self,
    ) -> Result<(Vec<EffectAssert>, Span, Option<DependsSet>), Diag> {
        let mut depends: Option<DependsSet> = None;
        let at = self.expect(TokenKind::At, "@")?;
        self.bump(); // `effects`
        self.expect(TokenKind::LParen, "(")?;
        let mut out = Vec::new();
        loop {
            let key_tok = self.peek_token().clone();
            let key = match &key_tok.kind {
                TokenKind::Ident(s) => s.clone(),
                _ => {
                    return Err(Diag::parse(
                        key_tok.span,
                        "expected `none:`, `publish:`, `causes:` or \
                         `depends:` inside `@effects(...)`",
                    ))
                }
            };
            self.bump();
            self.expect(TokenKind::Colon, ":")?;
            self.expect(TokenKind::LBrace, "{")?;
            let mut items: Vec<String> = Vec::new();
            loop {
                if matches!(self.peek(), TokenKind::RBrace) {
                    break;
                }
                let t = self.peek_token().clone();
                match &t.kind {
                    TokenKind::Ident(s) => {
                        // A topic shared between binaries lives in a
                        // central catalog and is imported under an
                        // alias (`t::SharedTopic`). Accepting
                        // only a bare ident meant the declared
                        // publish set could name app-local topics
                        // only — so the contract worth having most
                        // ("this binary is the only one permitted to
                        // publish X") was the one it could not state.
                        let mut name = s.clone();
                        self.bump();
                        while matches!(self.peek(), TokenKind::ColonColon) {
                            self.bump();
                            let seg = self.peek_token().clone();
                            match &seg.kind {
                                TokenKind::Ident(s2) => {
                                    name.push_str("::");
                                    name.push_str(s2);
                                    self.bump();
                                }
                                _ => {
                                    return Err(Diag::parse(
                                        seg.span,
                                        "expected a name after `::` in an `@effects` set",
                                    ))
                                }
                            }
                        }
                        // #382 phase 3: `knowledge(delta)` /
                        // `knowledge(*)` instantiations.
                        let name = self.finish_class_name(name)?;
                        items.push(name);
                        if matches!(self.peek(), TokenKind::Comma) {
                            self.bump();
                        }
                        continue;
                    }
                    TokenKind::StringLit(s) => {
                        items.push(s.clone());
                        self.bump();
                    }
                    _ => {
                        return Err(Diag::parse(
                            t.span,
                            "expected an effect class / topic name",
                        ))
                    }
                }
                if matches!(self.peek(), TokenKind::Comma) {
                    self.bump();
                }
            }
            self.expect(TokenKind::RBrace, "}")?;
            match key.as_str() {
                // #345: `is: {…}` attaches user classes to a
                // FRONTIER entry — an `@ffi` fn or a locus wrapping
                // one. This is the classification half; propagation
                // and assertion are the same engine as the built-ins.
                "is" => {
                    let mut classes = Vec::new();
                    for it in &items {
                        let c = match EffectClass::from_ident(it) {
                            Some(c) => c,
                            None => EffectClass::User(self.intern_effect(it)),
                        };
                        classes.push(c);
                    }
                    out.push(EffectAssert::Carries(classes));
                }
                // #354: the CLOSED dual of `none:`. Same class
                // resolution — including the user-class interning
                // fallback, which the `causes` arm originally omitted
                // and which made user classes unusable there.
                "only" => {
                    let mut classes = Vec::new();
                    for it in &items {
                        classes.push(
                            EffectClass::from_ident(it).unwrap_or_else(|| {
                                EffectClass::User(self.intern_effect(it))
                            }),
                        );
                    }
                    out.push(EffectAssert::Only(classes));
                }
                "none" => {
                    let mut classes = Vec::new();
                    for it in &items {
                        match EffectClass::from_ident(it)
                            .or_else(|| {
                                Some(EffectClass::User(
                                    self.intern_effect(it),
                                ))
                            })
                        {
                            Some(c) => classes.push(c),
                            None => {
                                return Err(Diag::parse(
                                    key_tok.span,
                                    format!(
                                        "unknown effect class `{}` — expected \
                                         one of syscall, block, time, entropy, \
                                         env, ffi, publish, spawn, recursion",
                                        it
                                    ),
                                ))
                            }
                        }
                    }
                    out.push(EffectAssert::Forbid(classes));
                }
                "publish" => {
                    out.push(EffectAssert::PublishSet(items));
                }
                // RFC #330. Collected here so the locus-annotation
                // path can lift it; on a fn it is rejected below,
                // because dependence enters through subscriptions and
                // those are declared per-locus.
                "depends" => {
                    depends = Some(DependsSet {
                        subjects: items,
                        span: key_tok.span,
                    });
                }
                "causes" => {
                    let mut classes = Vec::new();
                    for it in &items {
                        // #345: user classes travel over the bus like
                        // built-ins, so `causes:` must accept them.
                        // Interning here was missed when user classes
                        // landed, which made the causal diagnostic
                        // unfollowable: it said "add the class to the
                        // declaration" and the declaration then failed
                        // to parse.
                        classes.push(
                            EffectClass::from_ident(it).unwrap_or_else(
                                || EffectClass::User(self.intern_effect(it)),
                            ),
                        );
                    }
                    out.push(EffectAssert::Causes(classes));
                }
                _ => {
                    return Err(Diag::parse(
                        key_tok.span,
                        format!(
                            "unknown `@effects` key `{}` — expected \
                             `none:`, `publish:`, or `causes:`",
                            key
                        ),
                    ))
                }
            }
            if matches!(self.peek(), TokenKind::Comma) {
                self.bump();
                continue;
            }
            break;
        }
        let close = self.expect(TokenKind::RParen, ")")?;
        Ok((out, at.span.merge(close.span), depends))
    }

    /// Consume a run of stacked `@no_*` effect assertions, returning
    /// them plus their merged span. Stops at the first `@` that isn't
    /// an effect assertion (so `@no_block @hot fn` and
    /// `@no_block @budget(...) fn` both parse).
    /// Intern a user effect-class name, returning its index.
    fn intern_effect(&mut self, name: &str) -> u16 {
        if let Some(i) = self.effect_names.iter().position(|n| n == name) {
            return i as u16;
        }
        self.effect_names.push(name.to_string());
        // Stays index-parallel with `effect_names`; a definition is
        // filled in later if the class is declared with one.
        self.effect_defs.push(None);
        (self.effect_names.len() - 1) as u16
    }

    /// GH #723: is `name` (the ident right after `@`) one of the
    /// fn-level CONTRACT decorators? They stack in any order, so they
    /// are parsed as one run by [`Parser::parse_fn_decorators`].
    ///
    /// `@ffi(...)` and `@export` are deliberately NOT here: they say
    /// what a declaration IS (an external binding, a wasm export), not
    /// what it promises, and each is exclusive with the other.
    fn is_fn_decorator(name: &str) -> bool {
        name == "unbounded"
            || name == "bounded_by"
            || name == "hot"
            || name == "budget"
            || name == "gated"
            || name == "rpc"
            || name == "idempotent"
            || name == "not_idempotent"
            || name == "raise"
            || name == "vectorize"
            || Self::effect_assert_for(name).is_some()
            || Self::is_effects_form(name)
    }

    /// GH #723: parse a run of fn-level contract decorators in ANY
    /// order — `@unbounded`, `@hot`, `@budget(...)`, the `@no_*`
    /// assertions and the general `@effects(...)`.
    ///
    /// Each one used to parse the `fn` itself and return, which is why
    /// they could not stack: the second decorator arrived at a parser
    /// already past the point where an `@` was admissible. Collecting
    /// them first and stamping the fn once makes order irrelevant, and
    /// leaves the *coherence* of a stack (a decorator twice, a
    /// contradictory pair) to check time, where the diagnostic can
    /// point at a decorator and name the other one.
    ///
    /// `depends` carries an RFC #330 `@effects(depends: {…})` clause
    /// back out: that clause is LOCUS-level, so only the caller knows
    /// whether what follows is a `locus` (legal) or a `fn` (rejected).
    fn parse_fn_decorators(
        &mut self,
        depends: &mut Option<DependsSet>,
    ) -> Result<FnDecorators, Diag> {
        let mut out = FnDecorators::default();
        loop {
            if !matches!(self.peek(), TokenKind::At) {
                break;
            }
            let name = match self.peek_at(1) {
                TokenKind::Ident(s) => s.clone(),
                _ => break,
            };
            if !Self::is_fn_decorator(&name) {
                break;
            }
            if name == "gated" {
                return Err(self.gated_refusal());
            }
            if name == "rpc" {
                let attr = self.parse_rpc_annotation()?;
                if out.rpc.is_some() {
                    return Err(Diag::parse(attr.span, "a fn takes one `@rpc`"));
                }
                out.note("rpc", attr.span);
                out.rpc = Some(attr);
                continue;
            }
            if name == "vectorize" {
                let attr = self.parse_vectorize_annotation()?;
                out.note("vectorize", attr.span);
                if out.vectorize.is_none() {
                    out.vectorize = Some(attr);
                }
                continue;
            }
            if name == "bounded_by" {
                let (bound, bspan) = self.parse_bounded_by_annotation()?;
                if out.bounded_by.is_none() {
                    out.bounded_by = Some(bound);
                }
                out.note("bounded_by", bspan);
                continue;
            }
            if name == "budget" {
                let (alloc, dims, bspan) = self.parse_budget_full()?;
                if alloc.is_some() {
                    out.budget = alloc;
                }
                out.quantities.extend(dims);
                out.note("budget", bspan);
                continue;
            }
            if Self::is_effects_form(&name) {
                let (mut asserts, aspan, dep) =
                    self.parse_effects_annotation_inner()?;
                if let Some(d) = dep {
                    if depends.is_some() {
                        return Err(Diag::parse(
                            d.span,
                            "duplicate `depends:` clause",
                        ));
                    }
                    *depends = Some(d);
                }
                out.effects.append(&mut asserts);
                out.note("effects", aspan);
                continue;
            }
            let at = self.expect(TokenKind::At, "@")?;
            self.bump(); // the decorator ident
            match name.as_str() {
                "unbounded" => out.unbounded = true,
                "hot" => out.hot = true,
                // GH #1530: the repo method's idempotency marker. Kept
                // as the decorator's name; `repo_check` reads it.
                "idempotent" | "not_idempotent" => {}
                // GH #1951 (item 2): `@raise fn conv(e: P) -> E` declares
                // the conversion an `or raise` applies from `P` to `E`.
                // Kept as the decorator's name (the check reads it); what
                // it implies of the fn's effects is an assertion like any
                // other: a conversion runs on an error path, so it makes
                // no syscall, publishes nothing, spawns nothing and never
                // blocks (it may allocate the error it returns).
                "raise" => out.effects.push(EffectAssert::Forbid(vec![
                    EffectClass::Syscall,
                    EffectClass::Publish,
                    EffectClass::Spawn,
                    EffectClass::Block,
                ])),
                _ => out.effects.push(
                    Self::effect_assert_for(&name)
                        .expect("is_fn_decorator admitted this name"),
                ),
            }
            out.note(&name, at.span);
        }
        Ok(out)
    }

    /// GH #2134 (F.63): `@vectorize` or `@vectorize(min_width: N)`, N a
    /// positive integer literal.
    fn parse_vectorize_annotation(&mut self) -> Result<VectorizeAttr, Diag> {
        let at = self.expect(TokenKind::At, "@")?;
        let word = self.bump(); // `vectorize`
        let mut span = at.span.merge(word.span);
        let mut min_width = None;
        if self.eat(&TokenKind::LParen) {
            let key = self.expect_ident("`min_width`")?;
            if key.name != "min_width" {
                return Err(Diag::parse(
                    key.span,
                    format!(
                        "`@vectorize` takes one argument, `min_width: N` (the \
                         narrowest vector, in lanes); `{}` is not one",
                        key.name
                    ),
                ));
            }
            self.expect(TokenKind::Colon, ":")?;
            let tok = self.bump();
            let n = match tok.kind {
                TokenKind::IntLit(n) if n >= 2 && n <= 1024 => n as u32,
                _ => {
                    return Err(Diag::parse(
                        tok.span,
                        "`min_width:` is a lane count, an integer literal from 2 to 1024",
                    ))
                }
            };
            min_width = Some(n);
            let close = self.expect(TokenKind::RParen, ")")?;
            span = span.merge(close.span);
        }
        Ok(VectorizeAttr { min_width, span })
    }

    /// GH #1490: `@bounded_by(<name>)` — the input that bounds a fn's or
    /// hook's growth. Returns the name as written (an identifier or a
    /// dotted name, `record` or `self.open_requests`; a keyword is
    /// admitted as a segment, since the name is documentation and is
    /// never resolved) and the annotation's span.
    ///
    /// Grammar: `'@' 'bounded_by' '(' NAME ('.' NAME)* ')'`.
    fn parse_bounded_by_annotation(&mut self) -> Result<(String, Span), Diag> {
        const SHAPE: &str = "`@bounded_by` takes one argument, the input that \
                             bounds the growth: `@bounded_by(record)`, \
                             `@bounded_by(open_requests)`. Write `@unbounded` \
                             instead while the bound is not yet understood.";
        let at = self.expect(TokenKind::At, "@")?;
        let kw = self.bump(); // `bounded_by`
        if !self.at(&TokenKind::LParen) {
            return Err(Diag::parse(at.span.merge(kw.span), SHAPE));
        }
        self.bump();
        let mut name = String::new();
        loop {
            let tok = self.peek_token().clone();
            let seg = match &tok.kind {
                TokenKind::Ident(s) => s.clone(),
                other => match other.keyword_lexeme() {
                    Some(kw) => kw.to_string(),
                    None => return Err(Diag::parse(tok.span, SHAPE)),
                },
            };
            self.bump();
            name.push_str(&seg);
            if !self.eat(&TokenKind::Dot) {
                break;
            }
            name.push('.');
        }
        if !self.at(&TokenKind::RParen) {
            return Err(Diag::parse(self.peek_token().span, SHAPE));
        }
        let close = self.bump();
        Ok((name, at.span.merge(close.span)))
    }

    /// Lever 2 (2026-07-16): `@budget(alloc_per_call = N)` — an opt-in
    /// hot-path contract on a free fn or locus method. Returns the
    /// per-call allocation budget `N` and the annotation span. The
    /// contract is enforced in `hale-types::budget_check`.
    ///
    /// Grammar: `'@' 'budget' '(' 'alloc_per_call' '=' INT ')'`.
    /// #265 step 5: `@budget` now accepts the quantitative
    /// dimensions alongside `alloc_per_call`, comma-separated —
    /// `@budget(alloc_per_call = 0, stack_bytes = 4096)`. Returns
    /// the alloc budget (unchanged semantics) plus the other
    /// dimensions.
    /// #265 step 6: `@phase_effects(birth: {alloc}, run: {})` —
    /// which effect classes each lifecycle phase may perform. A
    /// phase listed with an empty set forbids everything; a phase
    /// omitted is unconstrained.
    fn parse_phase_effects_annotation(&mut self) -> Result<PhaseEffects, Diag> {
        let at = self.expect(TokenKind::At, "@")?;
        self.bump(); // `phase_effects`
        self.expect(TokenKind::LParen, "(")?;
        let mut phases: Vec<(String, Vec<EffectClass>)> = Vec::new();
        loop {
            let key_tok = self.peek_token().clone();
            let phase = match &key_tok.kind {
                TokenKind::Ident(s) => s.clone(),
                _ => {
                    return Err(Diag::parse(
                        key_tok.span,
                        "expected a lifecycle phase name (`birth`, `run`, \
                         `drain`, `dissolve`, or a handler name)",
                    ))
                }
            };
            self.bump();
            self.expect(TokenKind::Colon, ":")?;
            self.expect(TokenKind::LBrace, "{")?;
            let mut classes = Vec::new();
            while !matches!(self.peek(), TokenKind::RBrace) {
                let t = self.peek_token().clone();
                let name = match &t.kind {
                    TokenKind::Ident(s) => s.clone(),
                    _ => {
                        return Err(Diag::parse(
                            t.span,
                            "expected an effect class name",
                        ))
                    }
                };
                // #392 §8: user classes join the phase contract's
                // closed set — the same interning fallback every
                // other class position has (`is:`, `only:`, `none:`,
                // `causes:`). Rejecting them here was the documented
                // deficiency that made `@phase_effects` blind to the
                // classes a program declares itself.
                classes.push(
                    EffectClass::from_ident(&name).unwrap_or_else(
                        || EffectClass::User(self.intern_effect(&name)),
                    ),
                );
                self.bump();
                if matches!(self.peek(), TokenKind::Comma) {
                    self.bump();
                }
            }
            self.expect(TokenKind::RBrace, "}")?;
            phases.push((phase, classes));
            if matches!(self.peek(), TokenKind::Comma) {
                self.bump();
                continue;
            }
            break;
        }
        let close = self.expect(TokenKind::RParen, ")")?;
        Ok(PhaseEffects { phases, span: at.span.merge(close.span) })
    }

    fn parse_budget_full(
        &mut self,
    ) -> Result<(Option<u32>, Vec<(QuantDim, u64)>, Span), Diag> {
        let at = self.expect(TokenKind::At, "@")?;
        let next = self.peek_token().clone();
        if !matches!(&next.kind, TokenKind::Ident(s) if s == "budget") {
            return Err(Diag::parse(next.span, "expected `budget` after `@`"));
        }
        self.bump();
        self.expect(TokenKind::LParen, "(")?;
        let mut alloc: Option<u32> = None;
        let mut dims: Vec<(QuantDim, u64)> = Vec::new();
        loop {
            let key_tok = self.peek_token().clone();
            let key = match &key_tok.kind {
                TokenKind::Ident(s) => s.clone(),
                _ => {
                    return Err(Diag::parse(
                        key_tok.span,
                        "expected a budget dimension (`alloc_per_call`, \
                         `stack_bytes`, `block_points`, `publish`, `fanout`)",
                    ))
                }
            };
            self.bump();
            // #382 phase 3: `@budget(knowledge(delta) = 1)` — an
            // indexed-family instantiation as a budget dimension.
            let key = self.finish_class_name(key)?;
            self.expect(TokenKind::Eq, "=")?;
            let n_tok = self.peek_token().clone();
            let n = match &n_tok.kind {
                TokenKind::IntLit(v) if *v >= 0 => *v as u64,
                _ => {
                    return Err(Diag::parse(
                        n_tok.span,
                        "expected a non-negative integer after `=`",
                    ))
                }
            };
            self.bump();
            // A repeated dimension used to overwrite silently, so
            // `@budget(alloc_per_call = 0, alloc_per_call = 5)`
            // enforced 5 — the author wrote a zero-alloc certificate
            // and got a ceiling of five with no diagnostic. Whichever
            // way precedence fell it would be a guess; the honest
            // answer is that the annotation is ambiguous.
            if key == "alloc_per_call" && alloc.is_some()
                || QuantDim::from_ident(&key)
                    .is_some_and(|d| dims.iter().any(|(e, _)| *e == d))
            {
                return Err(Diag::parse(
                    key_tok.span,
                    format!(
                        "budget dimension `{}` is given twice — the \
                         later value would silently replace the \
                         earlier one. State it once.",
                        key
                    ),
                ));
            }
            if key == "alloc_per_call" {
                alloc = Some(n as u32);
            } else if let Some(d) = QuantDim::from_ident(&key) {
                dims.push((d, n));
            } else if EffectClass::from_ident(&key).is_none() {
                // #382 phase 3 companion: `@budget(<user class> = N)`
                // bounds calls to declared carriers of the class.
                // Interned like every user-class reference; an
                // undeclared name is rejected at check with a
                // did-you-mean, not silently zero.
                let idx = self.intern_effect(&key);
                if dims
                    .iter()
                    .any(|(e, _)| *e == QuantDim::UserClass(idx))
                {
                    return Err(Diag::parse(
                        key_tok.span,
                        format!(
                            "budget dimension `{}` is given twice — the \
                             later value would silently replace the \
                             earlier one. State it once.",
                            key
                        ),
                    ));
                }
                dims.push((QuantDim::UserClass(idx), n));
            } else {
                return Err(Diag::parse(
                    key_tok.span,
                    format!(
                        "budget dimension `{}` is a built-in effect class \
                         — the counted built-ins keep their own keys \
                         (`publish`, `block_points`, `alloc_per_call`)",
                        key
                    ),
                ));
            }
            if matches!(self.peek(), TokenKind::Comma) {
                self.bump();
                continue;
            }
            break;
        }
        let close = self.expect(TokenKind::RParen, ")")?;
        Ok((alloc, dims, at.span.merge(close.span)))
    }


    /// Stage-1 FFI (2026-05-22): parse `@ffi("c")` — the
    /// annotation prefix that marks the following `fn` declaration
    /// as an external C-ABI binding. Stage 1 accepts only the
    /// literal `"c"`; future ABIs (e.g. `"system"`) would extend
    /// the set. The annotation is only valid in front of a
    /// top-level free fn at Stage 1 (the dispatch in
    /// `parse_top_decl` enforces this).
    ///
    /// Grammar: `'@' 'ffi' '(' STRING ')'`.
    fn parse_ffi_annotation(&mut self) -> Result<FfiAnnotation, Diag> {
        let at = self.expect(TokenKind::At, "@")?;
        let next = self.peek_token().clone();
        let is_ffi = matches!(&next.kind, TokenKind::Ident(s) if s == "ffi");
        if !is_ffi {
            return Err(Diag::parse(
                next.span,
                "expected `ffi` after `@`",
            ));
        }
        self.bump();
        self.expect(TokenKind::LParen, "(")?;
        let abi_tok = self.peek_token().clone();
        let abi = match &abi_tok.kind {
            TokenKind::StringLit(s) => {
                self.bump();
                s.clone()
            }
            _ => {
                return Err(Diag::parse(
                    abi_tok.span,
                    "expected ABI string literal — `@ffi(\"c\")` (native) or \
                     `@ffi(\"js\")` (wasm host import)",
                ));
            }
        };
        // `"c"` = a linked native C symbol; `"js"` = a browser/wasm host
        // import (WASM plan), provided by the JS loader. Both lower to an
        // LLVM `declare`; under wasm an undefined import becomes a host
        // import in the `env` module.
        if abi != "c" && abi != "js" {
            return Err(Diag::parse(
                abi_tok.span,
                format!(
                    "unsupported FFI ABI {:?} — expected `\"c\"` or `\"js\"`",
                    abi
                ),
            ));
        }
        let close = self.expect(TokenKind::RParen, ")")?;
        Ok(FfiAnnotation {
            abi,
            span: at.span.merge(close.span),
        })
    }

    // === interface =======================================

    fn parse_interface_decl(&mut self) -> Result<InterfaceDecl, Diag> {
        let kw = self.expect(TokenKind::Interface, "interface")?;
        let name = self.expect_decl_name("interface name")?;
        self.expect(TokenKind::LBrace, "{")?;
        let mut methods = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace) {
            // Each method: `fn name(params...) -> ret;` — bodyless.
            // Default methods (with bodies) are deferred.
            let kw_fn = self.expect(TokenKind::Fn, "fn")?;
            let mname = self.expect_decl_name("method name")?;
            self.expect(TokenKind::LParen, "(")?;
            let mut params = Vec::new();
            if !matches!(self.peek(), TokenKind::RParen) {
                params.push(self.parse_param()?);
                while self.eat(&TokenKind::Comma) {
                    params.push(self.parse_param()?);
                }
            }
            let close = self.expect(TokenKind::RParen, ")")?;
            let ret = if self.eat(&TokenKind::Arrow) {
                Some(self.parse_type_expr()?)
            } else {
                None
            };
            // GH #732: the same contextual `fallible(E)` marker a fn
            // declaration takes.
            let fallible = self.parse_fallible_marker_opt()?;
            self.expect(TokenKind::Semi, ";")?;
            methods.push(InterfaceMethodSig {
                doc: crate::ast::Doc::NONE,
                name: mname,
                params,
                ret,
                fallible,
                span: kw_fn.span.merge(close.span),
            });
        }
        let close = self.expect(TokenKind::RBrace, "}")?;
        Ok(InterfaceDecl {
            doc: crate::ast::Doc::NONE,
            name,
            methods,
            span: kw.span.merge(close.span),
            id: NodeId::NONE,
        })
    }

    // === locus ===========================================

    fn parse_locus_decl(&mut self) -> Result<LocusDecl, Diag> {
        // Phase 2: optional `main` modifier — `main locus App { ... }`.
        // `main` is a contextual keyword (lexes as Ident); accepting
        // it here at locus-decl prefix position frees the identifier
        // for use as a struct field / local elsewhere.
        let is_main = matches!(
            self.peek(),
            TokenKind::Ident(s) if s == "main"
        );
        if is_main {
            self.bump();
        }
        let kw = self.expect(TokenKind::Locus, "locus")?;
        let name = self.expect_decl_name("locus name")?;
        // m63: optional `<K, V, ...>` generic param list right
        // after the locus name. Same shape as fn / type generic
        // params — codegen monomorphizes on use sites.
        let generics = self.parse_generic_params_opt()?;

        let mut annotations = Vec::new();
        if self.eat(&TokenKind::Colon) {
            self.parse_locus_header_item(&mut annotations)?;
            while self.eat(&TokenKind::Comma) {
                self.parse_locus_header_item(&mut annotations)?;
            }
        }

        self.expect(TokenKind::LBrace, "{")?;
        let mut members = Vec::new();
        while !self.at(&TokenKind::RBrace) && !matches!(self.peek(), TokenKind::Eof) {
            members.push(self.parse_locus_member()?);
        }
        let close = self.expect(TokenKind::RBrace, "}")?;
        // Reject `bindings { }` and `placement { }` blocks in
        // non-main loci at parse time so the diagnostic cites the
        // offending span directly. Both are deployment seams (per
        // F.31) and live at main only.
        if !is_main {
            for m in &members {
                if let LocusMember::Bindings(bb) = m {
                    return Err(Diag::parse(
                        bb.span,
                        format!(
                            "`bindings` block is only valid inside `main \
                             locus`; locus `{}` is not declared with the \
                             `main` modifier",
                            name.name
                        ),
                    ));
                }
                if let LocusMember::Topology(tb) = m {
                    return Err(Diag::parse(
                        tb.span,
                        format!(
                            "`topology` block is only valid inside `main \
                             locus`; locus `{}` is not declared with the \
                             `main` modifier",
                            name.name
                        ),
                    ));
                }
                if let LocusMember::Placement(pb) = m {
                    return Err(Diag::parse(
                        pb.span,
                        format!(
                            "`placement` block is only valid inside `main \
                             locus`; locus `{}` is not declared with the \
                             `main` modifier",
                            name.name
                        ),
                    ));
                }
                if let LocusMember::Claims(cb) = m {
                    return Err(Diag::parse(
                        cb.span,
                        format!(
                            "`claims` block is only valid inside `main \
                             locus`; locus `{}` is not declared with the \
                             `main` modifier. Main is the closed-world \
                             gate — bundle-wide claims cannot be \
                             evaluated anywhere earlier",
                            name.name
                        ),
                    ));
                }
            }
        }
        Ok(LocusDecl {
            doc: crate::ast::Doc::NONE,
            imported: false,
            display: None,
            phase_effects: None,
            depends: None,
            supervised: false,
            sealed: false,
            repo: None,
            runs_under: None,
            name,
            is_main,
            export: false,
            generics,
            annotations,
            form: None,
            locality: None,
            bounded: false,
            members,
            span: kw.span.merge(close.span),
            id: NodeId::NONE,
        })
    }

    /// Phase 4 (C2): `fleet locus NAME { params { … } placement { … }
    /// bindings { … } claims { … } }`. Each block at most once, in any
    /// order; nothing else, since a fleet never runs: no `fn`, no
    /// lifecycle, no `bus`.
    fn parse_fleet_decl(&mut self) -> Result<FleetDecl, Diag> {
        let kw = self.peek_token().clone();
        self.bump(); // `fleet`
        self.expect(TokenKind::Locus, "locus")?;
        let name = self.expect_decl_name("fleet name")?;
        self.expect(TokenKind::LBrace, "{")?;
        let mut params: Option<ParamsBlock> = None;
        let mut placement: Option<Vec<FleetPlacement>> = None;
        let mut bindings: Option<BindingsBlock> = None;
        let mut claims: Option<ClaimsBlock> = None;
        while !self.at(&TokenKind::RBrace) && !matches!(self.peek(), TokenKind::Eof) {
            let tok = self.peek_token().clone();
            let word = match &tok.kind {
                TokenKind::Ident(w) => w.clone(),
                _ => String::new(),
            };
            let twice = |what: &str| {
                Diag::parse(
                    tok.span,
                    format!("fleet locus `{}` has a second `{what}` block; write each block once", name.name),
                )
            };
            match word.as_str() {
                "params" => {
                    if params.is_some() {
                        return Err(twice("params"));
                    }
                    params = Some(self.parse_params_block()?);
                }
                "placement" => {
                    if placement.is_some() {
                        return Err(twice("placement"));
                    }
                    placement = Some(self.parse_fleet_placement()?);
                }
                "bindings" => {
                    if bindings.is_some() {
                        return Err(twice("bindings"));
                    }
                    bindings = Some(self.parse_bindings_block()?);
                }
                "claims" => {
                    if claims.is_some() {
                        return Err(twice("claims"));
                    }
                    claims = Some(self.parse_claims_block()?);
                }
                _ => {
                    return Err(Diag::parse(
                        tok.span,
                        format!(
                            "a fleet locus holds `params`, `placement`, `bindings` and `claims`: \
                             it is checked as one graph and never runs, so `{}` has no place in \
                             fleet locus `{}`",
                            if word.is_empty() { "this" } else { word.as_str() },
                            name.name
                        ),
                    ));
                }
            }
        }
        let close = self.expect(TokenKind::RBrace, "}")?;
        let Some(params) = params else {
            return Err(Diag::parse(
                name.span,
                format!(
                    "fleet locus `{}` has no `params` block: a fleet's params are its instances, \
                     each another seed's `main locus` (`oms: oms::Oms;`)",
                    name.name
                ),
            ));
        };
        let written = params
            .params
            .iter()
            .filter_map(|p| match &p.ty {
                Some(TypeExpr::Named { path, .. }) if path.segments.len() == 2 => Some((
                    p.name.name.clone(),
                    path.segments[0].name.clone(),
                    path.segments[1].name.clone(),
                )),
                _ => None,
            })
            .collect();
        Ok(FleetDecl {
            name,
            params,
            placement: placement.unwrap_or_default(),
            bindings,
            claims,
            span: kw.span.merge(close.span),
            written,
        })
    }

    /// `placement { oms: host("box-a"); gw: replicas(2); }` inside a
    /// fleet locus: one default per instance, a host by name or a
    /// replica count.
    fn parse_fleet_placement(&mut self) -> Result<Vec<FleetPlacement>, Diag> {
        self.bump(); // `placement`
        self.expect(TokenKind::LBrace, "{")?;
        let mut out = Vec::new();
        while !self.at(&TokenKind::RBrace) && !matches!(self.peek(), TokenKind::Eof) {
            let instance = self.expect_ident("instance name")?;
            self.expect(TokenKind::Colon, ":")?;
            let head = self.peek_token().clone();
            let spec = match &head.kind {
                TokenKind::Ident(w) if w == "host" => {
                    let mut hosts = Vec::new();
                    loop {
                        let head = self.peek_token().clone();
                        if !matches!(&head.kind, TokenKind::Ident(w) if w == "host") {
                            return Err(Diag::parse(head.span, "after `,` a fleet placement names another `host(\"<name>\")`"));
                        }
                        self.bump();
                        self.expect(TokenKind::LParen, "(")?;
                        let t = self.peek_token().clone();
                        let TokenKind::StringLit(h) = &t.kind else {
                            return Err(Diag::parse(t.span, "`host(…)` names its host as a string: `host(\"box-a\")`"));
                        };
                        hosts.push(h.clone());
                        self.bump();
                        self.expect(TokenKind::RParen, ")")?;
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    FleetPlacementSpec::Hosts(hosts)
                }
                TokenKind::Ident(w) if w == "replicas" => {
                    self.bump();
                    self.expect(TokenKind::LParen, "(")?;
                    let t = self.peek_token().clone();
                    let TokenKind::IntLit(n) = t.kind else {
                        return Err(Diag::parse(t.span, "`replicas(…)` takes a count: `replicas(2)`"));
                    };
                    self.bump();
                    self.expect(TokenKind::RParen, ")")?;
                    FleetPlacementSpec::Replicas(n.max(0) as u64)
                }
                _ => {
                    return Err(Diag::parse(
                        head.span,
                        "a fleet placement is `host(\"<name>\")` or `replicas(<n>)`",
                    ));
                }
            };
            let semi = self.expect(TokenKind::Semi, ";")?;
            out.push(FleetPlacement { span: instance.span.merge(semi.span), instance, spec });
        }
        self.expect(TokenKind::RBrace, "}")?;
        Ok(out)
    }

    /// One item in a locus header's post-`:` list: a tier or projection
    /// annotation. `serves <Contract>` was a perspective conformance
    /// clause; perspectives were removed (F.55), and it is told so.
    fn parse_locus_header_item(&mut self, annotations: &mut Vec<LocusAnnotation>) -> Result<(), Diag> {
        if matches!(self.peek(), TokenKind::Ident(s) if s == "serves") && matches!(self.peek_at(1), TokenKind::Ident(_)) {
            return Err(removed_perspective(self.peek_token().span, "`serves`"));
        }
        annotations.push(self.parse_locus_annotation()?);
        Ok(())
    }

    fn parse_locus_annotation(&mut self) -> Result<LocusAnnotation, Diag> {
        match self.peek() {
            TokenKind::Ident(kw) if kw == "tier" => {
                self.bump();
                match self.peek().clone() {
                    TokenKind::IntLit(n) => {
                        self.bump();
                        Ok(LocusAnnotation::Tier(n))
                    }
                    other => Err(Diag::parse(
                        self.peek_token().span,
                        format!(
                            "`tier` takes an integer memory-locality \
                             tier, e.g. `locus Cache : tier 1`; got {:?}",
                            other
                        ),
                    )),
                }
            }
            TokenKind::Ident(kw) if kw == "projection" => {
                self.bump();
                let class = match self.peek() {
                    TokenKind::Ident(kw) if kw == "rich" => {
                        self.bump();
                        ProjectionClass::Rich
                    }
                    TokenKind::Ident(kw) if kw == "chunked" => {
                        self.bump();
                        ProjectionClass::Chunked
                    }
                    TokenKind::Ident(kw) if kw == "recognition" => {
                        let kw_span = self.bump().span;
                        // v1.x-3: recognition REQUIRES
                        // `(cap=N, <sub_mode>)`. No default sub-mode;
                        // bare `: projection recognition` is rejected.
                        // Same forcing-function discipline as the
                        // 2026-05-12 two-channel rule — the user
                        // names the storage commitment at the
                        // declaration site.
                        if !matches!(self.peek(), TokenKind::LParen) {
                            return Err(Diag::parse(
                                kw_span,
                                "`: projection recognition` requires a sub-mode \
                                 commitment. Spell one of \
                                 `recognition(cap=N, fixed_cell(bytes=K))`, \
                                 `recognition(cap=N, shared_slab(bytes=K))`, \
                                 `recognition(cap=N, spillover(bytes=K))`, \
                                 `recognition(cap=N, summary_only)`. \
                                 v1.x-3 locks this in as a forcing function — \
                                 the substrate doesn't pick a default for you."
                                    .to_string(),
                            ));
                        }
                        let params = self.parse_recognition_params()?;
                        ProjectionClass::Recognition(Some(params))
                    }
                    other => {
                        return Err(Diag::parse(
                            self.peek_token().span,
                            format!("expected projection class, got {:?}", other),
                        ));
                    }
                };
                Ok(LocusAnnotation::Projection(class))
            }
            other => Err(Diag::parse(
                self.peek_token().span,
                format!(
                    "expected a locus header annotation after `:` — \
                     `tier <N>` (memory locality), `projection \
                     <rich|chunked|recognition(...)>` — got {:?}. (Thread placement is not \
                     a locus annotation; it lives in main's \
                     `placement {{ }}` block.)",
                    other
                ),
            )),
        }
    }

    /// v1.x-3: parse the `(cap=N, <sub_mode>)` arg block of a
    /// `: projection recognition(...)` locus annotation. Caller has
    /// confirmed the next token is `LParen`.
    ///
    /// Grammar:
    ///   `(` `cap` `=` IntLit `,` recognition_sub_mode `)`
    ///   recognition_sub_mode :=
    ///       `fixed_cell` `(` `bytes` `=` IntLit `)`
    ///     | `shared_slab` `(` `bytes` `=` IntLit `)`
    ///     | `spillover`  `(` `bytes` `=` IntLit `)`
    ///     | `summary_only`
    ///
    /// `cap`, `bytes`, and the four sub-mode names lex as Ident —
    /// they're contextual keywords only valid inside this block,
    /// keeping the math-shaped identifier pool free outside it
    /// (same F.10-style discipline as `approx` / `within`).
    fn parse_recognition_params(&mut self) -> Result<RecognitionParams, Diag> {
        self.expect(TokenKind::LParen, "`(` after `recognition`")?;

        // cap = <IntLit>
        let cap_tok = self.peek_token().clone();
        let cap_name = match self.peek() {
            TokenKind::Ident(s) => s.clone(),
            other => {
                return Err(Diag::parse(
                    cap_tok.span,
                    format!(
                        "expected `cap` inside `recognition(...)`, got {:?}",
                        other
                    ),
                ));
            }
        };
        if cap_name != "cap" {
            return Err(Diag::parse(
                cap_tok.span,
                format!(
                    "expected `cap` inside `recognition(...)`, got `{}`",
                    cap_name
                ),
            ));
        }
        self.bump();
        self.expect(TokenKind::Eq, "`=` after `cap`")?;
        let cap_val = self.expect_positive_int_lit("cap")?;

        self.expect(TokenKind::Comma, "`,` between `cap` and sub-mode")?;

        // <sub_mode>
        let sub_tok = self.peek_token().clone();
        let sub_name = match self.peek() {
            TokenKind::Ident(s) => s.clone(),
            other => {
                return Err(Diag::parse(
                    sub_tok.span,
                    format!(
                        "expected recognition sub-mode (one of `fixed_cell`, \
                         `shared_slab`, `spillover`, `summary_only`), got {:?}",
                        other
                    ),
                ));
            }
        };
        self.bump();
        let sub_mode = match sub_name.as_str() {
            "fixed_cell" => RecognitionSubMode::FixedCell,
            "shared_slab" => RecognitionSubMode::SharedSlab,
            "spillover" => RecognitionSubMode::Spillover,
            "summary_only" => RecognitionSubMode::SummaryOnly,
            other => {
                return Err(Diag::parse(
                    sub_tok.span,
                    format!(
                        "unknown recognition sub-mode `{}`; expected one of \
                         `fixed_cell`, `shared_slab`, `spillover`, `summary_only`",
                        other
                    ),
                ));
            }
        };

        self.expect(TokenKind::RParen, "`)` closing `recognition(...)`")?;
        Ok(RecognitionParams {
            cap: cap_val,
            sub_mode,
        })
    }

    fn expect_positive_int_lit(&mut self, field: &str) -> Result<u64, Diag> {
        let tok = self.peek_token().clone();
        match self.peek() {
            TokenKind::IntLit(n) => {
                let n = *n;
                self.bump();
                if n <= 0 {
                    return Err(Diag::parse(
                        tok.span,
                        format!("`{}` must be a positive integer literal", field),
                    ));
                }
                Ok(n as u64)
            }
            other => Err(Diag::parse(
                tok.span,
                format!(
                    "expected positive integer literal for `{}`, got {:?}",
                    field, other
                ),
            )),
        }
    }

    fn parse_locus_member(&mut self) -> Result<LocusMember, Diag> {
        match self.peek() {
            TokenKind::Ident(kw) if kw == "params" => self.parse_params_block().map(LocusMember::Params),
            TokenKind::Ident(kw) if kw == "contract" => self.parse_contract_block().map(LocusMember::Contract),
            TokenKind::Ident(kw) if kw == "bus" => self.parse_bus_block().map(LocusMember::Bus),
            TokenKind::Ident(kw) if kw == "capacity" => self.parse_capacity_block().map(LocusMember::Capacity),
            // A lifecycle word at member position is the hook when its
            // declaration follows (`run() { … }`, `run { … }`,
            // `accept(c: Child) { … }`); the words are contextual, so
            // the same spelling names a field, local or free fn
            // elsewhere.
            TokenKind::Ident(kw) if is_lifecycle_word(kw) => {
                self.parse_lifecycle_decl().map(LocusMember::Lifecycle)
            }
            // F.61: locus modes were removed. `mode bulk(…) { … }` is
            // refused at the word and parsed on as the `fn` it now is.
            TokenKind::Ident(_) if self.at_removed_mode_decl() => {
                self.refuse_removed_mode_decl();
                let fn_decl = self.parse_fn_decl(false)?;
                Ok(LocusMember::Fn(fn_decl))
            }
            TokenKind::Ident(kw) if kw == "on_failure" => self.parse_failure_decl().map(LocusMember::Failure),
            TokenKind::Ident(kw) if kw == "closure" => self.parse_closure_decl().map(LocusMember::Closure),
            TokenKind::Fn => {
                let fn_decl = self.parse_fn_decl(false)?;
                self.reject_hook_name_as_method(&fn_decl.name);
                Ok(LocusMember::Fn(fn_decl))
            }
            // The fn-level contract decorators on a locus member:
            // `@unbounded` (GH #18 item 1 — on a method or on a
            // lifecycle hook, `@unbounded run { … }`), `@budget(...)`,
            // `@hot`, and the #265 effect assertions. GH #723: they
            // stack in any order, so the run is collected first and
            // stamped on the member once.
            TokenKind::At => {
                let is_fn_deco = matches!(self.peek_at(1),
                    TokenKind::Ident(s) if Self::is_fn_decorator(s));
                if !is_fn_deco {
                    return Err(Diag::parse(
                        self.peek_token().span,
                        "the only `@` annotations valid on a locus member are \
                         `@unbounded` (on a `fn` or a lifecycle hook — \
                         acknowledge an intentionally-unbounded body), \
                         `@bounded_by(<name>)` (where `@unbounded` goes — \
                         name the input that bounds the growth), \
                         `@budget(alloc_per_call = N)` (on a `fn` — a per-call \
                         allocation contract), `@hot` (on a `fn` — \
                         hot-path certification, promotes the hot-path lint \
                         to errors), `@rpc` (on a handler — a row of its \
                         seed's default surface), and the \
                         effect assertions (`@no_syscall` … / `@effects(...)`, \
                         on a `fn`)",
                    ));
                }
                // A member-level `depends:` has no locus to belong to
                // here (it precedes the `locus` itself), so the clause
                // is rejected rather than parsed into silence.
                let mut depends: Option<DependsSet> = None;
                let decos = self.parse_fn_decorators(&mut depends)?;
                if let Some(d) = depends {
                    return Err(Diag::parse(
                        d.span,
                        "`depends:` is a locus-level contract — put \
                         `@effects(depends: {…})` on the `locus`, not on \
                         one of its members. Dependence enters through \
                         the subscriptions declared in the locus's \
                         `bus {}` block.",
                    ));
                }
                match self.peek() {
                    TokenKind::Fn => {
                        let mut fn_decl = self.parse_fn_decl(false)?;
                        self.reject_hook_name_as_method(&fn_decl.name);
                        decos.apply_to_fn(&mut fn_decl);
                        Ok(LocusMember::Fn(fn_decl))
                    }
                    // F.61: a decorated `mode bulk(…)`, refused as the bare
                    // one is and parsed on as a `fn` carrying the decorators.
                    TokenKind::Ident(_) if self.at_removed_mode_decl() => {
                        self.refuse_removed_mode_decl();
                        let mut fn_decl = self.parse_fn_decl(false)?;
                        decos.apply_to_fn(&mut fn_decl);
                        Ok(LocusMember::Fn(fn_decl))
                    }
                    TokenKind::Ident(kw) if is_lifecycle_word(kw) => {
                        // A lifecycle hook takes `@unbounded` or
                        // `@bounded_by(<name>)` (GH #1490) and nothing
                        // else: a hook is one-shot (so a per-call ceiling
                        // has no calls to divide by) and it is not a fn a
                        // caller can assert over. `LifecycleDecl`
                        // therefore carries the flag and the bound rather
                        // than a decorator list, which is also why a
                        // repeat or the pair is caught here instead of at
                        // check time.
                        let (what, who, it) = ("a lifecycle hook", "a hook", "the hook");
                        let silencer = |n: &str| n == "unbounded" || n == "bounded_by";
                        if let Some(d) = decos.written.iter().find(|d| !silencer(&d.name)) {
                            return Err(Diag::parse(
                                d.span,
                                format!(
                                    "`@{}` can't precede {what} \
                                     — {who} takes `@unbounded` or \
                                     `@bounded_by(<name>)` and nothing \
                                     else. Put the other contracts on a \
                                     `fn` {it} calls.",
                                    d.name
                                ),
                            ));
                        }
                        if let Some(d) = decos.written.get(1) {
                            let first = &decos.written[0].name;
                            return Err(Diag::parse(
                                d.span,
                                if &d.name == first {
                                    format!(
                                        "duplicate `@{}` on {what} \
                                         — state it once",
                                        d.name
                                    )
                                } else {
                                    bounded_by_with_unbounded("this hook")
                                },
                            ));
                        }
                        let mut lc = self.parse_lifecycle_decl()?;
                        lc.unbounded = decos.unbounded;
                        lc.bounded_by = decos.bounded_by;
                        if let Some(s) = decos.span {
                            lc.span = s.merge(lc.span);
                        }
                        Ok(LocusMember::Lifecycle(lc))
                    }
                    _ => Err(Diag::parse(
                        self.peek_token().span,
                        format!(
                            "expected `fn` after {} (or a lifecycle hook \
                             — `run`, `birth`, … — after \
                             `@unbounded` or `@bounded_by(<name>)`)",
                            decos.written_list()
                        ),
                    )),
                }
            }
            TokenKind::Const => self.parse_const_decl().map(LocusMember::Const),
            TokenKind::Type => self.parse_type_decl().map(LocusMember::Type),
            // Phase 2 contextual keyword — `bindings { ... }`.
            // Lexes as Ident; recognized as a member-introducer
            // here. The "must be inside `main locus`" check fires
            // in `parse_locus_decl` after the body is parsed.
            TokenKind::Ident(s) if s == "bindings" => {
                self.parse_bindings_block().map(LocusMember::Bindings)
            }
            // F.31 contextual keyword — `placement { ... }`.
            // Lexes as Ident; recognized as a member-introducer
            // here. The "must be inside `main locus`" check
            // fires in `parse_locus_decl` (parallel to bindings).
            TokenKind::Ident(s) if s == "placement" => {
                self.parse_placement_block().map(LocusMember::Placement)
            }
            // Topology Phase 1b contextual keyword — `topology
            // { ... }`. Lexes as Ident; recognized here. The
            // "must be inside `main locus`" check fires in
            // `parse_locus_decl` (parallel to placement/bindings).
            TokenKind::Ident(s) if s == "topology" => {
                self.parse_topology_block().map(LocusMember::Topology)
            }
            // GH #382 phase 1 contextual keyword — `claims { ... }`.
            // Lexes as Ident; recognized here. The "must be inside
            // `main locus`" check fires in `parse_locus_decl`
            // (parallel to placement/bindings).
            TokenKind::Ident(s) if s == "claims" => {
                self.parse_claims_block().map(LocusMember::Claims)
            }
            // F.27 v2 contextual keyword — `birth_check { EXPR }
            // -> violate NAME;`. Lexes as Ident; recognized here.
            TokenKind::Ident(s) if s == "birth_check" => {
                self.parse_birth_check_decl().map(LocusMember::BirthCheck)
            }
            // GH #1530 step 2 contextual keyword — `seam { … }` or
            // `seam name(x: T) { … }`.
            TokenKind::Ident(s)
                if s == crate::ast::seam_words::SEAM
                    && matches!(self.peek_at(1), TokenKind::LBrace | TokenKind::Ident(_)) =>
            {
                self.parse_seam_decl().map(LocusMember::Seam)
            }
            other => Err(Diag::parse(
                self.peek_token().span,
                format!("expected locus member, got {:?}", other),
            )),
        }
    }

    /// GH #1530 step 2: a seam. The closed flow, `seam { SOURCE -> HOP ->
    /// … ; [or end; | or violate NAME;] }`, and the callable one, `seam
    /// NAME(x: T) [-> R] { x -> HOP -> … ; [or end;] }`. A hop is `self`
    /// or a `self.` path; the chain ends at its `;`.
    fn parse_seam_decl(&mut self) -> Result<SeamDecl, Diag> {
        use crate::ast::seam_words;
        let kw = self.bump(); // `seam`
        let (name, param, ret) = if let TokenKind::Ident(_) = self.peek() {
            let name = self.expect_ident("seam name")?;
            self.expect(TokenKind::LParen, "(")?;
            let pname = self.expect_ident("the seam's entry parameter")?;
            self.expect(TokenKind::Colon, ":")?;
            let ty = self.parse_type_expr()?;
            let close = self.expect(TokenKind::RParen, ")")?;
            let param = Param { doc: crate::ast::Doc::NONE, span: pname.span.merge(close.span), name: pname, ty, default: None, secret: false };
            let ret = if self.eat(&TokenKind::Arrow) { Some(self.parse_type_expr()?) } else { None };
            (Some(name), Some(param), ret)
        } else {
            (None, None, None)
        };
        self.expect(TokenKind::LBrace, "{")?;
        let head = self.parse_expr()?;
        let mut hops = Vec::new();
        while self.eat(&TokenKind::Arrow) {
            let start = self.peek_token().span;
            if !matches!(self.peek(), TokenKind::KwSelf) {
                return Err(Diag::parse(
                    start,
                    "a seam's hop is `self` or a `self.` path (`self.desk`, `self.wire.decode`): the chain is \
                     static, so each hop is a method or a child of the locus",
                ));
            }
            self.bump();
            let mut path = Vec::new();
            let mut end = start;
            while self.eat(&TokenKind::Dot) {
                let seg = self.expect_member_name("a hop's name")?;
                end = seg.span;
                path.push(seg);
            }
            hops.push(SeamHop { path, span: start.merge(end) });
        }
        self.expect(TokenKind::Semi, ";")?;
        if hops.is_empty() {
            return Err(Diag::parse(head.span(), "a seam has at least one hop: `source -> self.hop;`"));
        }
        let on_failure = if matches!(self.peek(), TokenKind::Ident(s) if s == seam_words::OR) {
            self.bump();
            let word = self.peek_token().clone();
            let f = match &word.kind {
                TokenKind::Ident(s) if s == seam_words::END => {
                    self.bump();
                    SeamFailure::End(word.span)
                }
                TokenKind::Ident(s) if s == seam_words::VIOLATE => {
                    self.bump();
                    SeamFailure::Violate(self.expect_ident("closure name")?)
                }
                _ => {
                    return Err(Diag::parse(
                        word.span,
                        "a seam's failure clause is `or end;` or `or violate <closure>;`",
                    ))
                }
            };
            self.expect(TokenKind::Semi, ";")?;
            Some(f)
        } else {
            None
        };
        let close = self.expect(TokenKind::RBrace, "}")?;
        Ok(SeamDecl { name, param, ret, head, hops, on_failure, span: kw.span.merge(close.span) })
    }

    /// F.27 v2: `birth_check { COND_EXPR } -> violate NAME[(PAYLOAD)];`.
    /// Parses as a declarative invariant check that runs after
    /// the locus's birth() body (and birth-epoch closures) at
    /// instantiation. If COND_EXPR returns true, NAME's
    /// closure violates with the locus's fully-constructed
    /// state. Multiple birth_check clauses are evaluated in
    /// declaration order; the first to fire short-circuits the
    /// rest.
    fn parse_birth_check_decl(&mut self) -> Result<BirthCheckDecl, Diag> {
        let kw_tok = self.peek_token().clone();
        self.bump(); // consume `birth_check` ident
        self.expect(TokenKind::LBrace, "{")?;
        let cond = self.parse_expr()?;
        self.expect(TokenKind::RBrace, "}")?;
        // `->` arrow. Lex's `Arrow` covers `->` if present;
        // otherwise the dash + > combo is what the existing
        // fail-disposition syntax uses. We require `->`.
        self.expect(TokenKind::Arrow, "->")?;
        let violate_kw = self.peek_token().clone();
        match &violate_kw.kind {
            TokenKind::Ident(s) if s == "violate" => {
                self.bump();
            }
            _ => {
                return Err(Diag::parse(
                    violate_kw.span,
                    format!(
                        "expected `violate` after `->` in birth_check, got {:?}",
                        violate_kw.kind
                    ),
                ));
            }
        }
        let closure_name = self.expect_ident("closure name")?;
        let payload = if matches!(self.peek(), TokenKind::LParen) {
            self.bump();
            let p = self.parse_expr()?;
            self.expect(TokenKind::RParen, ")")?;
            Some(p)
        } else {
            None
        };
        let semi = self.expect(TokenKind::Semi, ";")?;
        Ok(BirthCheckDecl {
            cond,
            closure_name,
            payload,
            span: kw_tok.span.merge(semi.span),
        })
    }

    /// `bindings { Topic: <transport> [where <constraint>, ...]; ... }`
    /// — Phase 2 surface, extended Form K (2026-05-20) with the
    /// optional `where`-clause carrying operational constraints
    /// (`intra_process`, `intra_machine`, `cross_machine`,
    /// `zero_copy`).
    fn parse_bindings_block(&mut self) -> Result<BindingsBlock, Diag> {
        let kw_tok = self.peek_token().clone();
        self.bump(); // consume `bindings` ident
        self.expect(TokenKind::LBrace, "{")?;
        let mut entries = Vec::new();
        let mut hubs = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace) {
            // GH #1417 (R4): `api: …` bound the program's API from the
            // `bindings` block; it is retired, and refused here with the
            // replacement. `api` is told from a topic name by the `:`
            // that follows it, as it was.
            if matches!(self.peek(), TokenKind::Ident(s) if s == "api")
                && matches!(self.peek_at(1), TokenKind::Colon)
            {
                return Err(Diag::parse(self.peek_token().span, RETIRED_API_BINDING));
            }
            // GH #527 B6: a binding may name an IMPORTED topic,
            // `alias::Topic`. The entry keeps its `Ident` shape with
            // the path joined by `::` — the same key
            // `BusSubject::canonical()` gives a qualified bus
            // subject, so every consumer that matches a binding
            // against publish/subscribe ends compares like with
            // like. Codegen resolves the joined name to the mangled
            // decl exactly as it does for qualified bus subjects.
            let topic = self.expect_joined_path("topic name")?;
            self.expect(TokenKind::Colon, ":")?;
            // GH #1417: `Topic: self.hub requires: [...], bound: N,
            // on_full: drop_old;`, a stream row of a hub instance.
            if self.at(&TokenKind::KwSelf) {
                hubs.push(self.parse_hub_binding(topic)?);
                continue;
            }
            let transport = self.parse_transport_spec()?;
            // F.36 Slice 2: optional codec(L { ... }) clause
            // between the transport and the `where` constraints.
            let codec = self.parse_codec_spec_opt()?;
            let constraints = self.parse_binding_constraints_opt()?;
            let semi = self.expect(TokenKind::Semi, ";")?;
            entries.push(BindingEntry {
                topic: topic.clone(),
                transport,
                constraints,
                codec,
                span: topic.span.merge(semi.span),
                id: NodeId::NONE,
            });
        }
        let close = self.expect(TokenKind::RBrace, "}")?;
        Ok(BindingsBlock {
            entries,
            hubs,
            span: kw_tok.span.merge(close.span),
        })
    }

    /// GH #1417: the rest of `Topic: self.hub requires: [R, …], bound: N,
    /// on_full: drop_old;`, the topic already read. The knobs are
    /// optional here and comma-separated, in any order, each once; what a
    /// stream row must state is the description's to say, not the
    /// parser's.
    fn parse_hub_binding(&mut self, topic: Ident) -> Result<HubBinding, Diag> {
        self.bump(); // `self`
        self.expect(TokenKind::Dot, ".")?;
        let instance = self.expect_ident("the hub param")?;
        let mut requires: Option<Vec<Ident>> = None;
        let mut bound: Option<(u64, Span)> = None;
        let mut on_full: Option<Ident> = None;
        let mut first = true;
        while !self.at(&TokenKind::Semi) {
            if !first {
                self.expect(TokenKind::Comma, ",")?;
            }
            first = false;
            let key_tok = self.peek_token().clone();
            let key = match &key_tok.kind {
                TokenKind::Ident(s) => s.clone(),
                other => {
                    return Err(Diag::parse(
                        key_tok.span,
                        format!("a hub binding takes `requires:`, `bound:` and `on_full:`, got {:?}", other),
                    ));
                }
            };
            let twice = || Diag::parse(key_tok.span, format!("`{key}:` is written twice"));
            match key.as_str() {
                "requires" => {
                    if requires.is_some() {
                        return Err(twice());
                    }
                    requires = Some(self.parse_requires_list()?);
                }
                "bound" => {
                    if bound.is_some() {
                        return Err(twice());
                    }
                    self.bump();
                    self.expect(TokenKind::Colon, ":")?;
                    let n_tok = self.peek_token().clone();
                    let TokenKind::IntLit(n) = n_tok.kind else {
                        return Err(Diag::parse(n_tok.span, "`bound:` takes a positive integer"));
                    };
                    self.bump();
                    bound = Some((n as u64, n_tok.span));
                }
                "on_full" => {
                    if on_full.is_some() {
                        return Err(twice());
                    }
                    self.bump();
                    self.expect(TokenKind::Colon, ":")?;
                    on_full = Some(self.expect_ident("`drop_old` or `drop_new`")?);
                }
                other => {
                    return Err(Diag::parse(
                        key_tok.span,
                        format!("a hub binding takes `requires:`, `bound:` and `on_full:`, got `{other}`"),
                    ));
                }
            }
        }
        let semi = self.expect(TokenKind::Semi, ";")?;
        Ok(HubBinding {
            span: topic.span.merge(semi.span),
            topic,
            instance,
            requires: requires.unwrap_or_default(),
            bound,
            on_full,
        })
    }

    /// A name in `bindings { }` that may be QUALIFIED through an
    /// import alias — `alias::Name`. Kept as one `Ident` whose name
    /// is the path joined by `::` (GH #527 B6); the cross-seed
    /// rename pass collapses it to the mangled declaration.
    fn expect_joined_path(&mut self, ctx: &str) -> Result<Ident, Diag> {
        let mut id = self.expect_ident(ctx)?;
        while matches!(self.peek(), TokenKind::ColonColon) {
            self.bump();
            let seg = self.expect_ident(ctx)?;
            id = Ident::new(format!("{}::{}", id.name, seg.name), id.span.merge(seg.span));
        }
        Ok(id)
    }

    /// F.36 Slice 2: `codec(LocusName { init1: val1, ... })` —
    /// pluggable codec instance on the binding. `codec` is a
    /// contextual ident keyword recognized only in binding-entry
    /// position. Mirrors the adapter-transport struct-init shape
    /// for parsing.
    fn parse_codec_spec_opt(&mut self) -> Result<Option<CodecSpec>, Diag> {
        let codec_kw = match self.peek() {
            TokenKind::Ident(s) if s == "codec" => self.peek_token().clone(),
            _ => return Ok(None),
        };
        self.bump(); // consume `codec`
        self.expect(TokenKind::LParen, "(")?;
        // GH #1034: a codec a library ships is named through the
        // import alias, `codec(lib::JsonCodec { })`.
        let locus = self.expect_joined_path("codec locus name")?;
        self.expect(TokenKind::LBrace, "{")?;
        let mut inits = Vec::new();
        if !self.at(&TokenKind::RBrace) {
            inits.push(self.parse_struct_init()?);
            while self.eat(&TokenKind::Comma) {
                if self.at(&TokenKind::RBrace) {
                    break;
                }
                inits.push(self.parse_struct_init()?);
            }
        }
        self.expect(TokenKind::RBrace, "}")?;
        let close_paren = self.expect(TokenKind::RParen, ")")?;
        Ok(Some(CodecSpec {
            locus,
            inits,
            span: codec_kw.span.merge(close_paren.span),
        }))
    }

    /// F.31 (2026-05-23): parse a `placement { field: SPEC; }`
    /// block. Caller has the `placement` ident as `peek()`.
    /// The "must be inside main locus" check fires later in
    /// `parse_locus_decl` (parallel to `bindings`).
    fn parse_placement_block(&mut self) -> Result<PlacementBlock, Diag> {
        let kw_tok = self.peek_token().clone();
        self.bump(); // consume `placement` ident
        self.expect(TokenKind::LBrace, "{")?;
        let mut entries = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace) {
            let field = self.expect_ident("field name")?;
            self.expect(TokenKind::Colon, ":")?;
            let spec = self.parse_placement_spec()?;
            let constraints = self.parse_placement_constraints_opt()?;
            let semi = self.expect(TokenKind::Semi, ";")?;
            entries.push(PlacementEntry {
                field: field.clone(),
                spec,
                constraints,
                span: field.span.merge(semi.span),
                id: NodeId::NONE,
            });
        }
        let close = self.expect(TokenKind::RBrace, "}")?;
        Ok(PlacementBlock {
            entries,
            span: kw_tok.span.merge(close.span),
        })
    }

    /// Topology Phase 1b: parse the `topology { }` block —
    /// `reserve cores R;` statements and `node N { l3 name { cores
    /// R; } }` declarations. Declare-only; the parser builds the
    /// static model, the typechecker validates it (unique ids /
    /// names, non-overlapping domains) and resolves
    /// `pinned(node =)` / `pinned(l3 =)` against it.
    ///
    /// The "must be inside `main locus`" check fires later in
    /// `parse_locus_decl` (parallel to placement/bindings).
    fn parse_topology_block(&mut self) -> Result<TopologyBlock, Diag> {
        let kw_tok = self.peek_token().clone();
        self.bump(); // consume `topology` ident
        self.expect(TokenKind::LBrace, "{")?;
        let mut reserved = Vec::new();
        let mut nodes = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace) {
            let tok = self.peek_token().clone();
            let head = match &tok.kind {
                TokenKind::Ident(s) => s.clone(),
                other => {
                    return Err(Diag::parse(
                        tok.span,
                        format!(
                            "expected `reserve` or `node` inside \
                             `topology {{ }}`, got {:?}",
                            other
                        ),
                    ));
                }
            };
            match head.as_str() {
                "reserve" => {
                    self.bump(); // `reserve`
                    let cores_tok = self.peek_token().clone();
                    match &cores_tok.kind {
                        TokenKind::Ident(s) if s == "cores" => {
                            self.bump();
                        }
                        _ => {
                            return Err(Diag::parse(
                                cores_tok.span,
                                "expected `cores` after `reserve` (e.g. \
                                 `reserve cores 0..3;`)"
                                    .to_string(),
                            ));
                        }
                    }
                    reserved.push(self.parse_core_set()?);
                    self.expect(
                        TokenKind::Semi,
                        "expected `;` after `reserve cores ...`",
                    )?;
                }
                "node" => {
                    nodes.push(self.parse_topology_node()?);
                }
                other => {
                    return Err(Diag::parse(
                        tok.span,
                        format!(
                            "unknown `topology` item `{}`; expected \
                             `reserve cores ...;` or `node N {{ ... }}`",
                            other
                        ),
                    ));
                }
            }
        }
        let close = self.expect(TokenKind::RBrace, "}")?;
        Ok(TopologyBlock {
            reserved,
            nodes,
            span: kw_tok.span.merge(close.span),
        })
    }

    /// One `node N { l3 name { cores R; } ... }` declaration.
    fn parse_topology_node(&mut self) -> Result<TopologyNode, Diag> {
        let kw_tok = self.peek_token().clone();
        self.bump(); // `node`
        let id_tok = self.peek_token().clone();
        let id = match &id_tok.kind {
            TokenKind::IntLit(v) => *v,
            other => {
                return Err(Diag::parse(
                    id_tok.span,
                    format!(
                        "expected an integer NUMA node id after `node`, \
                         got {:?}",
                        other
                    ),
                ));
            }
        };
        self.bump();
        self.expect(TokenKind::LBrace, "expected `{` after `node N`")?;
        let mut domains = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace) {
            domains.push(self.parse_l3_domain()?);
        }
        let close =
            self.expect(TokenKind::RBrace, "expected `}` to close `node`")?;
        Ok(TopologyNode {
            id,
            id_span: id_tok.span,
            domains,
            span: kw_tok.span.merge(close.span),
        })
    }

    /// One `l3 <name> { cores R; }` cache-domain declaration.
    fn parse_l3_domain(&mut self) -> Result<L3Domain, Diag> {
        let kw_tok = self.peek_token().clone();
        match &kw_tok.kind {
            TokenKind::Ident(s) if s == "l3" => {
                self.bump();
            }
            other => {
                return Err(Diag::parse(
                    kw_tok.span,
                    format!(
                        "expected `l3 <name> {{ ... }}` inside `node`, \
                         got {:?}",
                        other
                    ),
                ));
            }
        }
        let name = self.expect_ident("l3 domain name")?;
        self.expect(TokenKind::LBrace, "expected `{` after `l3 <name>`")?;
        // Body: a single `cores R;` statement.
        let cores_tok = self.peek_token().clone();
        match &cores_tok.kind {
            TokenKind::Ident(s) if s == "cores" => {
                self.bump();
            }
            _ => {
                return Err(Diag::parse(
                    cores_tok.span,
                    "expected `cores <range|set>;` inside the `l3` body \
                     (e.g. `cores 4..11;`)"
                        .to_string(),
                ));
            }
        }
        let cores = self.parse_core_set()?;
        self.expect(TokenKind::Semi, "expected `;` after `cores ...`")?;
        let close =
            self.expect(TokenKind::RBrace, "expected `}` to close `l3`")?;
        Ok(L3Domain {
            name,
            cores,
            span: kw_tok.span.merge(close.span),
        })
    }

    /// F.35 (2026-05-28): the optional `where <c>, <c>, ...`
    /// suffix on a placement entry. Mirrors the binding-constraint
    /// shape (Form K) — same `where` keyword token, same comma
    /// separation, same "unknown ident → diagnostic" lookup.
    fn parse_placement_constraints_opt(
        &mut self,
    ) -> Result<Vec<SpannedPlacementConstraint>, Diag> {
        if !self.eat_word("where") {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        out.push(self.parse_placement_constraint()?);
        while self.eat(&TokenKind::Comma) {
            out.push(self.parse_placement_constraint()?);
        }
        Ok(out)
    }

    fn parse_placement_constraint(
        &mut self,
    ) -> Result<SpannedPlacementConstraint, Diag> {
        let tok = self.peek_token().clone();
        let name = match &tok.kind {
            TokenKind::Ident(s) => s.clone(),
            other => {
                return Err(Diag::parse(
                    tok.span,
                    format!(
                        "expected placement constraint name (async_io), got {:?}",
                        other
                    ),
                ));
            }
        };
        self.bump();
        match PlacementConstraint::from_ident(&name) {
            Some(kind) => Ok(SpannedPlacementConstraint {
                kind,
                span: tok.span,
            }),
            None => Err(Diag::parse(
                tok.span,
                format!(
                    "unknown placement constraint `{}` — expected `async_io`",
                    name
                ),
            )),
        }
    }

    /// F.31: parse one placement spec — `cooperative` /
    /// `cooperative(pool = X)` / `pinned` / `pinned(core = N)` /
    /// `pinned(cores = A..B | A..=B | {a, b, c})` (topology
    /// Phase 1a). Both head keywords are contextual Idents.
    fn parse_placement_spec(&mut self) -> Result<PlacementSpec, Diag> {
        let head_tok = self.peek_token().clone();
        let head = match &head_tok.kind {
            TokenKind::Ident(s) => s.clone(),
            other => {
                return Err(Diag::parse(
                    head_tok.span,
                    format!(
                        "expected placement spec (`cooperative` or `pinned`), \
                         got {:?}",
                        other
                    ),
                ));
            }
        };
        self.bump();
        match head.as_str() {
            "cooperative" => {
                // `cooperative` takes a comma-separated attribute
                // list: an optional `pool = NAME` and (2026-08-12)
                // at most one affinity (`core`/`cores`/`node`/`l3`)
                // binding the pool's worker THREAD to a core set —
                // the same forms `pinned(...)` takes. Bare
                // `cooperative` is pool `main`, no mask.
                let mut pool: Option<Ident> = None;
                let mut affinity = PinAffinity::Any;
                let mut affinity_set = false;
                if matches!(self.peek(), TokenKind::LParen) {
                    self.bump();
                    loop {
                        let kw_tok = self.peek_token().clone();
                        let kw = match &kw_tok.kind {
                            TokenKind::Ident(s) => s.clone(),
                            other => {
                                return Err(Diag::parse(
                                    kw_tok.span,
                                    format!(
                                        "expected `pool`, `core`, `cores`, \
                                         `node`, or `l3` inside \
                                         `cooperative(...)`, got {:?}",
                                        other
                                    ),
                                ));
                            }
                        };
                        match kw.as_str() {
                            "pool" => {
                                if pool.is_some() {
                                    return Err(Diag::parse(
                                        kw_tok.span,
                                        "`cooperative(...)` already has a \
                                         `pool`"
                                            .to_string(),
                                    ));
                                }
                                self.bump();
                                self.expect(
                                    TokenKind::Eq,
                                    "expected `=` after `pool`",
                                )?;
                                pool = Some(self.expect_ident("pool name")?);
                            }
                            "core" | "cores" | "node" | "l3" => {
                                if affinity_set {
                                    return Err(Diag::parse(
                                        kw_tok.span,
                                        format!(
                                            "`cooperative(...)` already has \
                                             an affinity; `{}` is a second \
                                             one (use just one of core / \
                                             cores / node / l3)",
                                            kw
                                        ),
                                    ));
                                }
                                self.bump();
                                self.expect(
                                    TokenKind::Eq,
                                    "expected `=` after affinity attribute",
                                )?;
                                affinity = match kw.as_str() {
                                    "core" => PinAffinity::Cores(
                                        CoreSpec::Single(
                                            self.parse_core_index()?,
                                        ),
                                    ),
                                    "cores" => PinAffinity::Cores(
                                        self.parse_core_set()?,
                                    ),
                                    "node" => PinAffinity::Node(
                                        self.parse_core_index()?,
                                    ),
                                    // "l3"
                                    _ => PinAffinity::L3(
                                        self.expect_ident("l3 domain name")?,
                                    ),
                                };
                                affinity_set = true;
                            }
                            // Topology Phase 1c: `replicas` is pinned-only —
                            // K cooperative loci on one pool share a single
                            // thread (not parallel).
                            "replicas" => {
                                return Err(Diag::parse(
                                    kw_tok.span,
                                    "`replicas` is only valid on a `pinned` \
                                     placement — K cooperative loci on one \
                                     pool would share a single thread, not \
                                     run in parallel. Use `pinned(cores = \
                                     A..B, replicas = K)` to fan out across \
                                     cores."
                                        .to_string(),
                                ));
                            }
                            _ => {
                                return Err(Diag::parse(
                                    kw_tok.span,
                                    format!(
                                        "unknown cooperative attribute `{}`; \
                                         expected `pool`, or an affinity \
                                         (`core` / `cores` / `node` / `l3`)",
                                        kw
                                    ),
                                ));
                            }
                        }
                        if self.eat(&TokenKind::Comma) {
                            if matches!(self.peek(), TokenKind::RParen) {
                                break;
                            }
                            continue;
                        }
                        break;
                    }
                    self.expect(
                        TokenKind::RParen,
                        "expected `)` after cooperative(...)",
                    )?;
                }
                Ok(PlacementSpec::Cooperative { pool, affinity })
            }
            "pinned" => {
                // `pinned` takes a comma-separated attribute list:
                // at most one affinity (`core`/`cores`/`node`/`l3`)
                // and, topology Phase 1c, an optional `replicas = K`.
                // Bare `pinned` (no parens) is `Any` affinity, one
                // instance.
                let mut affinity = PinAffinity::Any;
                let mut affinity_set = false;
                let mut replicas: Option<i64> = None;
                if matches!(self.peek(), TokenKind::LParen) {
                    self.bump();
                    loop {
                        let kw_tok = self.peek_token().clone();
                        let kw = match &kw_tok.kind {
                            TokenKind::Ident(s) => s.clone(),
                            other => {
                                return Err(Diag::parse(
                                    kw_tok.span,
                                    format!(
                                        "expected `core`, `cores`, `node`, \
                                         `l3`, or `replicas` inside \
                                         `pinned(...)`, got {:?}",
                                        other
                                    ),
                                ));
                            }
                        };
                        match kw.as_str() {
                            "core" | "cores" | "node" | "l3" => {
                                if affinity_set {
                                    return Err(Diag::parse(
                                        kw_tok.span,
                                        format!(
                                            "`pinned(...)` already has an \
                                             affinity; `{}` is a second one \
                                             (use just one of core / cores / \
                                             node / l3)",
                                            kw
                                        ),
                                    ));
                                }
                                self.bump();
                                self.expect(
                                    TokenKind::Eq,
                                    "expected `=` after affinity attribute",
                                )?;
                                affinity = match kw.as_str() {
                                    "core" => PinAffinity::Cores(
                                        CoreSpec::Single(
                                            self.parse_core_index()?,
                                        ),
                                    ),
                                    "cores" => PinAffinity::Cores(
                                        self.parse_core_set()?,
                                    ),
                                    "node" => PinAffinity::Node(
                                        self.parse_core_index()?,
                                    ),
                                    // "l3"
                                    _ => PinAffinity::L3(
                                        self.expect_ident("l3 domain name")?,
                                    ),
                                };
                                affinity_set = true;
                            }
                            // Topology Phase 1c: parallelism sugar.
                            "replicas" => {
                                if replicas.is_some() {
                                    return Err(Diag::parse(
                                        kw_tok.span,
                                        "`pinned(...)` already has a \
                                         `replicas` count"
                                            .to_string(),
                                    ));
                                }
                                self.bump();
                                self.expect(
                                    TokenKind::Eq,
                                    "expected `=` after `replicas`",
                                )?;
                                replicas = Some(self.parse_core_index()?);
                            }
                            _ => {
                                return Err(Diag::parse(
                                    kw_tok.span,
                                    format!(
                                        "unknown pinned attribute `{}`; \
                                         expected `core` (one CPU), `cores` \
                                         (a range `A..B` / `A..=B` or set \
                                         `{{a, b, c}}`), `node` / `l3` (a \
                                         topology domain), or `replicas` (fan \
                                         into K single-threaded instances)",
                                        kw
                                    ),
                                ));
                            }
                        }
                        if self.eat(&TokenKind::Comma) {
                            // trailing comma before `)` is allowed
                            if matches!(self.peek(), TokenKind::RParen) {
                                break;
                            }
                            continue;
                        }
                        break;
                    }
                    self.expect(
                        TokenKind::RParen,
                        "expected `)` after pinned(...)",
                    )?;
                }
                Ok(PlacementSpec::Pinned { affinity, replicas })
            }
            other => Err(Diag::parse(
                head_tok.span,
                format!(
                    "expected `cooperative` or `pinned` as placement spec, got `{}`",
                    other
                ),
            )),
        }
    }

    /// One non-negative integer CPU index (an IntLit token).
    fn parse_core_index(&mut self) -> Result<i64, Diag> {
        let n_tok = self.peek_token().clone();
        let n = match &n_tok.kind {
            TokenKind::IntLit(v) => *v,
            other => {
                return Err(Diag::parse(
                    n_tok.span,
                    format!(
                        "expected integer CPU index, got {:?}",
                        other
                    ),
                ));
            }
        };
        self.bump();
        Ok(n)
    }

    /// Topology Phase 1a: the value of `pinned(cores = ...)` —
    /// either a literal range `A..B` / `A..=B` (same inclusivity
    /// rules as expression ranges) or a brace set `{a, b, c}`
    /// (trailing comma allowed). Bounds are integer literals:
    /// placement is a closed-world deployment seam, so the core
    /// set must be static.
    fn parse_core_set(&mut self) -> Result<CoreSpec, Diag> {
        if matches!(self.peek(), TokenKind::LBrace) {
            self.bump();
            let mut cores = vec![self.parse_core_index()?];
            while self.eat(&TokenKind::Comma) {
                if matches!(self.peek(), TokenKind::RBrace) {
                    break;
                }
                cores.push(self.parse_core_index()?);
            }
            self.expect(
                TokenKind::RBrace,
                "expected `}` after core set",
            )?;
            return Ok(CoreSpec::Set(cores));
        }
        let lo_tok = self.peek_token().clone();
        let lo = self.parse_core_index()?;
        let inclusive = if self.eat(&TokenKind::DotDot) {
            false
        } else if self.eat(&TokenKind::DotDotEq) {
            true
        } else {
            return Err(Diag::parse(
                lo_tok.span,
                "expected a core range (`A..B` / `A..=B`) or set \
                 (`{a, b, c}`) after `cores =` — for a single CPU \
                 use `pinned(core = N)`"
                    .to_string(),
            ));
        };
        let hi = self.parse_core_index()?;
        Ok(CoreSpec::Range { lo, hi, inclusive })
    }

    /// Form K (2026-05-20): the optional `where <c>, <c>, ...`
    /// suffix on a binding entry. `where` is a contextual keyword,
    /// recognized here after the entry. Each constraint is a bare
    /// identifier matched against
    /// `BindingConstraint::from_ident`. Unknown idents produce
    /// a diagnostic citing the constraint span.
    fn parse_binding_constraints_opt(
        &mut self,
    ) -> Result<Vec<SpannedBindingConstraint>, Diag> {
        if !self.eat_word("where") {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        out.push(self.parse_binding_constraint()?);
        while self.eat(&TokenKind::Comma) {
            out.push(self.parse_binding_constraint()?);
        }
        Ok(out)
    }

    fn parse_binding_constraint(
        &mut self,
    ) -> Result<SpannedBindingConstraint, Diag> {
        let tok = self.peek_token().clone();
        let name = match &tok.kind {
            TokenKind::Ident(s) => s.clone(),
            other => {
                return Err(Diag::parse(
                    tok.span,
                    format!(
                        "expected binding constraint name (intra_process / \
                         intra_machine / cross_machine / zero_copy), got {:?}",
                        other
                    ),
                ));
            }
        };
        self.bump();
        match BindingConstraint::from_ident(&name) {
            Some(kind) => Ok(SpannedBindingConstraint {
                kind,
                span: tok.span,
            }),
            None => Err(Diag::parse(
                tok.span,
                format!(
                    "unknown binding constraint `{}` — expected one of \
                     intra_process, intra_machine, cross_machine, zero_copy",
                    name
                ),
            )),
        }
    }

    /// Transport constructor.
    ///
    /// Two shapes:
    /// - `unix("/path/to/sock")` or `unix("/path", role: listen)` —
    ///   the substrate-provided transport. The optional `role:`
    ///   kwarg overrides the typechecker's role inference from the
    ///   bus block.
    /// - `MyNatsAdapter { url: "...", ... }` — user-supplied
    ///   protocol-layer transport (Wave B of the bus-transport
    ///   redesign). The named locus must structurally satisfy
    ///   `__StdBusAdapter`; the field-init block matches the
    ///   locus's params block. Detected by the head being a
    ///   capitalized identifier (locus naming convention).
    fn parse_transport_spec(&mut self) -> Result<TransportSpec, Diag> {
        let head_tok = self.peek_token().clone();
        let head_name = match &head_tok.kind {
            TokenKind::Ident(s) => s.clone(),
            other => {
                return Err(Diag::parse(
                    head_tok.span,
                    format!(
                        "expected transport constructor `unix` or adapter locus name, got {:?}",
                        other
                    ),
                ));
            }
        };
        self.bump();
        // GH #1034: an adapter a library ships is named through the
        // import alias, `alias::Adapter { ... }` — joined into one
        // name exactly as a qualified binding topic is (GH #527 B6).
        // The case rule below reads the LAST segment.
        let mut head_name = head_name;
        let mut head_span = head_tok.span;
        while matches!(self.peek(), TokenKind::ColonColon) {
            self.bump();
            let seg = self.expect_ident("adapter locus name")?;
            head_name = format!("{}::{}", head_name, seg.name);
            head_span = head_span.merge(seg.span);
        }
        let last_seg = head_name.rsplit("::").next().unwrap_or(&head_name);
        // Wave B: a capitalized head is an adapter locus literal.
        // unix is the only lowercase keyword; everything else
        // capitalized routes to the Adapter branch.
        if last_seg.chars().next().map_or(false, |c| c.is_ascii_uppercase()) {
            let lb = self.expect(TokenKind::LBrace, "{")?;
            let mut inits = Vec::new();
            if !self.at(&TokenKind::RBrace) {
                inits.push(self.parse_struct_init()?);
                while self.eat(&TokenKind::Comma) {
                    if self.at(&TokenKind::RBrace) {
                        break;
                    }
                    inits.push(self.parse_struct_init()?);
                }
            }
            let close = self.expect(TokenKind::RBrace, "}")?;
            let _ = lb;
            return Ok(TransportSpec::Adapter {
                locus: Ident::new(head_name, head_span),
                inits,
                span: head_span.merge(close.span),
            });
        }
        match head_name.as_str() {
            "unix" => {
                self.expect(TokenKind::LParen, "(")?;
                let path = self.expect_string_literal("unix path")?;
                let mut role: Option<TransportRole> = None;
                while self.eat(&TokenKind::Comma) {
                    let key = self.expect_ident("unix kwarg name")?;
                    self.expect(TokenKind::Colon, ":")?;
                    match key.name.as_str() {
                        "role" => {
                            let tok = self.peek_token().clone();
                            let role_name = match &tok.kind {
                                TokenKind::Ident(s) => s.clone(),
                                other => {
                                    return Err(Diag::parse(
                                        tok.span,
                                        format!(
                                            "expected `connect` or `listen` for `role:`, \
                                             got {:?}",
                                            other
                                        ),
                                    ));
                                }
                            };
                            self.bump();
                            role = Some(match role_name.as_str() {
                                "connect" => TransportRole::Connect,
                                "listen" => TransportRole::Listen,
                                other => {
                                    return Err(Diag::parse(
                                        tok.span,
                                        format!(
                                            "expected `connect` or `listen` for `role:`, \
                                             got `{}`",
                                            other
                                        ),
                                    ));
                                }
                            });
                        }
                        other => {
                            return Err(Diag::parse(
                                key.span,
                                format!(
                                    "unknown `unix` kwarg `{}` (recognized: `role`)",
                                    other
                                ),
                            ));
                        }
                    }
                }
                let close = self.expect(TokenKind::RParen, ")")?;
                Ok(TransportSpec::Unix {
                    path,
                    role,
                    span: head_tok.span.merge(close.span),
                })
            }
            "shm_ring" => {
                // Form K4b + K7 (2026-05-20): SHM ring transport.
                // `shm_ring("/name", slot_count: N, on_overflow: <policy>)`.
                // Name is required; slot_count defaults to 128;
                // on_overflow is REQUIRED (no default) — Form K7
                // forces the user to think about back-pressure
                // semantics for each high-throughput topic.
                self.expect(TokenKind::LParen, "(")?;
                let name = self.expect_string_literal("shm_ring name")?;
                let mut slot_count: u64 = 128;
                let mut overflow: Option<ShmRingOverflow> = None;
                let mut layout: Option<Ident> = None;
                let mut buffer_size: Option<u64> = None;
                while self.eat(&TokenKind::Comma) {
                    let key = self.expect_ident("shm_ring kwarg name")?;
                    self.expect(TokenKind::Colon, ":")?;
                    match key.name.as_str() {
                        "layout" => {
                            layout = Some(self.expect_ident(
                                "ring_layout name for `layout:`",
                            )?);
                        }
                        "buffer_size" => {
                            let tok = self.peek_token().clone();
                            match tok.kind {
                                TokenKind::IntLit(n) if n > 0 => {
                                    self.bump();
                                    buffer_size = Some(n as u64);
                                }
                                TokenKind::IntLit(_) => {
                                    return Err(Diag::parse(
                                        tok.span,
                                        "shm_ring `buffer_size:` must be a positive \
                                         byte count"
                                            .to_string(),
                                    ));
                                }
                                other => {
                                    return Err(Diag::parse(
                                        tok.span,
                                        format!(
                                            "expected positive integer for shm_ring \
                                             `buffer_size:`, got {:?}",
                                            other
                                        ),
                                    ));
                                }
                            }
                        }
                        "slot_count" => {
                            let tok = self.peek_token().clone();
                            match tok.kind {
                                TokenKind::IntLit(n) if n > 0 => {
                                    self.bump();
                                    slot_count = n as u64;
                                }
                                TokenKind::IntLit(n) => {
                                    return Err(Diag::parse(
                                        tok.span,
                                        format!(
                                            "shm_ring slot_count must be positive, got {}",
                                            n
                                        ),
                                    ));
                                }
                                other => {
                                    return Err(Diag::parse(
                                        tok.span,
                                        format!(
                                            "expected positive integer for shm_ring \
                                             `slot_count:`, got {:?}",
                                            other
                                        ),
                                    ));
                                }
                            }
                        }
                        "on_overflow" => {
                            let tok = self.peek_token().clone();
                            let policy_name = match &tok.kind {
                                TokenKind::Ident(s) => s.clone(),
                                other => {
                                    return Err(Diag::parse(
                                        tok.span,
                                        format!(
                                            "expected `block`, `drop`, or `fail` for \
                                             `on_overflow:`, got {:?}",
                                            other
                                        ),
                                    ));
                                }
                            };
                            self.bump();
                            overflow = Some(match ShmRingOverflow::from_ident(&policy_name) {
                                Some(p) => p,
                                None => {
                                    return Err(Diag::parse(
                                        tok.span,
                                        format!(
                                            "unknown `on_overflow` policy `{}` \
                                             (expected `block`, `drop`, or `fail`)",
                                            policy_name
                                        ),
                                    ));
                                }
                            });
                        }
                        other => {
                            return Err(Diag::parse(
                                key.span,
                                format!(
                                    "unknown `shm_ring` kwarg `{}` (recognized: \
                                     `slot_count`, `on_overflow`, `layout`, \
                                     `buffer_size`)",
                                    other
                                ),
                            ));
                        }
                    }
                }
                let close = self.expect(TokenKind::RParen, ")")?;
                let overflow = overflow.ok_or_else(|| {
                    Diag::parse(
                        head_tok.span.merge(close.span),
                        "shm_ring binding requires `on_overflow:` (one of \
                         `block`, `drop`, `fail`) — Form K7 has no default \
                         back-pressure policy; pick one explicitly. `block` \
                         waits for the consumer; `drop` overwrites (silent \
                         data loss); `fail` panics on ring-full"
                            .to_string(),
                    )
                })?;
                Ok(TransportSpec::ShmRing {
                    name,
                    slot_count,
                    overflow,
                    layout,
                    buffer_size,
                    span: head_tok.span.merge(close.span),
                })
            }
            other => Err(Diag::parse(
                head_tok.span,
                format!(
                    "unknown transport constructor `{}` (recognized: `unix(...)`, \
                     `shm_ring(...)`, or a capitalized adapter locus name with a \
                     `{{ ... }}` block; in-memory delivery is absence-of-entry)",
                    other
                ),
            )),
        }
    }

    fn expect_string_literal(&mut self, ctx: &str) -> Result<String, Diag> {
        let tok = self.peek_token().clone();
        match tok.kind {
            TokenKind::StringLit(s) => {
                self.bump();
                Ok(s)
            }
            _ => Err(Diag::parse(
                tok.span,
                format!("expected string literal for {}", ctx),
            )),
        }
    }

    /// F.22 `capacity { pool X of T; heap Y of T; ... }`.
    /// `pool` and `heap` lex as plain idents (not reserved); the
    /// parser recognizes them contextually so the surrounding
    /// identifier pool stays unreserved.
    fn parse_capacity_block(&mut self) -> Result<CapacityBlock, Diag> {
        let kw = self.expect_word("capacity")?;
        self.expect(TokenKind::LBrace, "{")?;
        let mut slots = Vec::new();
        while !self.at(&TokenKind::RBrace)
            && !matches!(self.peek(), TokenKind::Eof)
        {
            slots.push(self.parse_capacity_slot()?);
        }
        let close = self.expect(TokenKind::RBrace, "}")?;
        Ok(CapacityBlock {
            slots,
            span: kw.span.merge(close.span),
        })
    }

    fn parse_capacity_slot(&mut self) -> Result<CapacitySlot, Diag> {
        let kind_ident =
            self.expect_ident("slot kind (`pool` or `heap`)")?;
        let kind = match kind_ident.name.as_str() {
            "pool" => CapacitySlotKind::Pool,
            "heap" => CapacitySlotKind::Heap,
            other => {
                return Err(Diag::parse(
                    kind_ident.span,
                    format!(
                        "expected `pool` or `heap` slot kind, got `{}`",
                        other
                    ),
                ));
            }
        };
        let name = self.expect_ident("slot name")?;
        self.expect_word("of")?;
        let elem_ty = self.parse_type_expr()?;
        // v1.x-FORM-4 optional trailing clause:
        //   `indexed_by <fieldname>`
        // Names a field of the cell type as the hashmap key.
        // Only meaningful on `@form(hashmap)` loci; ignored
        // elsewhere (typecheck flags misuse).
        let indexed_by = if self.eat_word("indexed_by") {
            Some(self.expect_ident("field name after `indexed_by`")?)
        } else {
            None
        };
        // `@form(heap)` optional trailing clause (contextual):
        //   `ordered_by min <fieldname>` / `ordered_by max <fieldname>`
        let ordered_by = if matches!(self.peek(), TokenKind::Ident(w) if w == "ordered_by") {
            let kw = self.bump().span;
            let dir_ident = self.expect_ident("`min` or `max` after `ordered_by`")?;
            let dir = match dir_ident.name.as_str() {
                "min" => OrderDir::Min,
                "max" => OrderDir::Max,
                other => {
                    return Err(Diag::parse(
                        dir_ident.span,
                        format!(
                            "expected `min` or `max` after `ordered_by`, got `{}` \
                             (`ordered_by min priority` puts the smallest key at the root)",
                            other
                        ),
                    ));
                }
            };
            let field = self.expect_ident("field name after `ordered_by min|max`")?;
            Some(SlotOrder { dir, span: kw.merge(field.span), field })
        } else {
            None
        };
        // F.22 v1.x-4 optional trailing clause:
        //   `as_parent_for <ChildLocus>`
        let as_parent_for = if self.eat_word("as_parent_for") {
            Some(self.expect_ident("child locus name after `as_parent_for`")?)
        } else {
            None
        };
        let semi = self.expect(TokenKind::Semi, ";")?;
        Ok(CapacitySlot {
            span: kind_ident.span.merge(semi.span),
            name,
            kind,
            elem_ty,
            as_parent_for,
            indexed_by,
            ordered_by,
        })
    }

    fn parse_params_block(&mut self) -> Result<ParamsBlock, Diag> {
        let kw = self.expect_word("params")?;
        self.expect(TokenKind::LBrace, "{")?;
        let mut params = Vec::new();
        while !self.at(&TokenKind::RBrace) && !matches!(self.peek(), TokenKind::Eof) {
            params.push(self.parse_param_decl()?);
        }
        let close = self.expect(TokenKind::RBrace, "}")?;
        Ok(ParamsBlock {
            params,
            span: kw.span.merge(close.span),
        })
    }

    fn parse_param_decl(&mut self) -> Result<ParamDecl, Diag> {
        let name = self.expect_decl_name("params field name")?;
        self.refuse_optional_mark(&name, "a locus param")?;
        let ty = if self.eat(&TokenKind::Colon) {
            // Could be inferred or a type expression. Check next.
            if self.at_word("inferred") {
                // Form: name : inferred ;
                self.bump();
                let semi = self.expect(TokenKind::Semi, ";")?;
                return Ok(ParamDecl {
                    doc: crate::ast::Doc::NONE,
                    span: name.span.merge(semi.span),
                    name,
                    ty: None,
                    init: ParamInit::Inferred,
                    id: NodeId::NONE,
                    serve: None,
                });
            }
            Some(self.parse_type_expr()?)
        } else {
            None
        };
        // Either `= expr ;`, `: inferred ;`, or just `;` (no default
        // — required at instantiation; no value declared at the
        // params block).
        let init = if self.eat(&TokenKind::Eq) {
            ParamInit::Value(self.parse_expr()?)
        } else if self.eat(&TokenKind::Colon) {
            // `name: T : inferred ;` form
            self.expect_word("inferred")?;
            ParamInit::Inferred
        } else if self.at(&TokenKind::Semi) {
            // No default; the value must be supplied at instantiation.
            // We model this as Inferred for now (treating "must come
            // from outside" the same way as "compiler/runtime
            // resolves"). Future: distinguish required-at-instantiation
            // from inferred-by-system.
            ParamInit::Inferred
        } else {
            return Err(Diag::parse(
                self.peek_token().span,
                "expected `=`, `: inferred`, or `;` for param init",
            ));
        };
        let semi = self.expect(TokenKind::Semi, ";")?;
        Ok(ParamDecl {
            doc: crate::ast::Doc::NONE,
            span: name.span.merge(semi.span),
            name,
            ty,
            init,
            id: NodeId::NONE,
            serve: None,
        })
    }

    fn parse_contract_block(&mut self) -> Result<ContractBlock, Diag> {
        let kw = self.expect_word("contract")?;
        if self.eat(&TokenKind::Colon) {
            self.expect_word("inferred")?;
            let semi = self.expect(TokenKind::Semi, ";")?;
            return Ok(ContractBlock {
                kind: ContractKind::Inferred,
                span: kw.span.merge(semi.span),
            });
        }
        self.expect(TokenKind::LBrace, "{")?;
        let mut members = Vec::new();
        while !self.at(&TokenKind::RBrace) && !matches!(self.peek(), TokenKind::Eof) {
            if self.at_gated() {
                return Err(self.gated_refusal());
            }
            let member = self.parse_contract_member()?;
            members.push(member);
        }
        let close = self.expect(TokenKind::RBrace, "}")?;
        Ok(ContractBlock {
            kind: ContractKind::Members(members),
            span: kw.span.merge(close.span),
        })
    }

    fn parse_contract_member(&mut self) -> Result<ContractMember, Diag> {
        let direction_tok = self.bump();
        let direction = match direction_tok.kind {
            TokenKind::Ident(kw) if kw == "expose" => ContractDirection::Expose,
            TokenKind::Ident(kw) if kw == "consume" => ContractDirection::Consume,
            other => {
                return Err(Diag::parse(
                    direction_tok.span,
                    format!("expected `expose` or `consume`, got {:?}", other),
                ));
            }
        };
        // Either: NAME : TYPE ;  or  inferred ;
        if self.eat_word("inferred") {
            let semi = self.expect(TokenKind::Semi, ";")?;
            return Ok(ContractMember {
                direction,
                name: ContractName::Inferred,
                ty: None,
                                span: direction_tok.span.merge(semi.span),
            });
        }
        let name =
            self.expect_ident("contract field name")?;
        self.expect(TokenKind::Colon, ":")?;
        let ty = self.parse_type_expr()?;
        let semi = self.expect(TokenKind::Semi, ";")?;
        Ok(ContractMember {
                        direction,
            name: ContractName::Named(name),
            ty: Some(ty),
            span: direction_tok.span.merge(semi.span),
        })
    }

    fn parse_bus_block(&mut self) -> Result<BusBlock, Diag> {
        let kw = self.expect_word("bus")?;
        self.expect(TokenKind::LBrace, "{")?;
        let mut members = Vec::new();
        while !self.at(&TokenKind::RBrace) && !matches!(self.peek(), TokenKind::Eof) {
            if self.at_gated() {
                return Err(self.gated_refusal());
            }
            let member = self.parse_bus_member()?;
            members.push(member);
        }
        let close = self.expect(TokenKind::RBrace, "}")?;
        Ok(BusBlock {
            members,
            span: kw.span.merge(close.span),
        })
    }

    fn parse_bus_member(&mut self) -> Result<BusMember, Diag> {
        match self.peek() {
            TokenKind::Ident(kw) if kw == "subscribe" => {
                let kw = self.bump();
                let subject = self.parse_bus_subject("subscribe")?;
                // `as IDENT`
                self.expect_kw_as()?;
                let handler = self.expect_ident("handler name")?;
                let ty = if self.eat_word("of") {
                    self.expect(TokenKind::Type, "type")?;
                    Some(self.parse_type_expr()?)
                } else {
                    None
                };
                // GH #255 phase 2: optional
                // `bounded(N, drop_old|drop_new)` — contextual
                // (`bounded` is an ordinary ident here).
                let bound = if matches!(
                    self.peek(), TokenKind::Ident(s) if s == "bounded")
                {
                    let b_tok = self.bump();
                    self.expect(TokenKind::LParen, "(")?;
                    let cap_tok = self.peek_token().clone();
                    let cap = match cap_tok.kind {
                        TokenKind::IntLit(v) if v > 0 => {
                            self.bump();
                            v
                        }
                        _ => {
                            return Err(Diag::parse(
                                cap_tok.span,
                                "subscribe `bounded(N, policy)` takes a \
                                 positive integer capacity",
                            ));
                        }
                    };
                    self.expect(TokenKind::Comma, ",")?;
                    let pol_ident =
                        self.expect_ident("shed policy")?;
                    let policy = match pol_ident.name.as_str() {
                        "drop_new" => ShedPolicy::DropNew,
                        "drop_old" => ShedPolicy::DropOld,
                        other => {
                            return Err(Diag::parse(
                                pol_ident.span,
                                format!(
                                    "unknown shed policy `{}` (expected \
                                     `drop_new` or `drop_old`; the policy \
                                     is mandatory with a subscriber bound)",
                                    other
                                ),
                            ));
                        }
                    };
                    let close_p = self.expect(TokenKind::RParen, ")")?;
                    Some(SubBound {
                        cap,
                        policy,
                        span: b_tok.span.merge(close_p.span),
                    })
                } else {
                    None
                };
                // Optional `where key == EXPR` (Phase 3).
                // `where` is already a reserved keyword (used in
                // form annotations); reuse the same TokenKind.
                let key_filter = if self.at_word("where") {
                    let where_tok = self.bump();
                    let key_kw = self.expect_ident("`key`")?;
                    if key_kw.name != "key" {
                        return Err(Diag::parse(
                            key_kw.span,
                            format!(
                                "expected `key` after `where` in \
                                 subscribe filter, got `{}`",
                                key_kw.name
                            ),
                        ));
                    }
                    self.expect(TokenKind::EqEq, "==")?;
                    // `_` sentinel for catch-unmatched, or an EXPR.
                    // The lexer treats bare `_` as an Ident with
                    // name "_" (its leading-byte rule accepts
                    // underscore).
                    let is_underscore = matches!(
                        self.peek(),
                        TokenKind::Ident(s) if s == "_"
                    );
                    // `replica` — contextual keyword in exactly this
                    // position (2026-08-12): the instance's replica
                    // index. Only when it stands ALONE (next token
                    // ends the clause), so `key == replica_count`
                    // or a const named replica in a larger
                    // expression still parse as expressions.
                    let is_replica = matches!(
                        self.peek(),
                        TokenKind::Ident(s) if s == "replica"
                    ) && matches!(self.peek_at(1), TokenKind::Semi);
                    let filter = if is_underscore {
                        self.bump();
                        KeyFilter::Unmatched {
                            span: where_tok.span,
                        }
                    } else if is_replica {
                        self.bump();
                        KeyFilter::Replica {
                            span: where_tok.span,
                        }
                    } else {
                        let expr = self.parse_expr()?;
                        KeyFilter::Specific {
                            expr,
                            span: where_tok.span,
                        }
                    };
                    Some(filter)
                } else {
                    None
                };
                let semi = self.expect(TokenKind::Semi, ";")?;
                Ok(BusMember::Subscribe {
                    subject,
                    handler,
                    ty,
                    key_filter,
                    bound,
                    span: kw.span.merge(semi.span),
                    id: NodeId::NONE,
                })
            }
            TokenKind::Ident(kw) if kw == "publish" => {
                let kw = self.bump();
                let subject = self.parse_bus_subject("publish")?;
                let ty = if self.eat_word("of") {
                    self.expect(TokenKind::Type, "type")?;
                    Some(self.parse_type_expr()?)
                } else {
                    None
                };
                let alias = if self.peek_is_kw_as() {
                    self.bump();
                    Some(self.expect_ident("alias")?)
                } else {
                    None
                };
                let semi = self.expect(TokenKind::Semi, ";")?;
                Ok(BusMember::Publish {
                    subject,
                    ty,
                    alias,
                                        span: kw.span.merge(semi.span),
                    id: NodeId::NONE,
                })
            }
            other => Err(Diag::parse(
                self.peek_token().span,
                format!("expected subscribe or publish, got {:?}", other),
            )),
        }
    }

    /// Parse a bus subscribe/publish subject — either a string
    /// literal (legacy form) or a topic-name identifier (new form
    /// per `topic Foo { ... }` decls). Typecheck enforces the
    /// "of type T" constraint per form.
    fn parse_bus_subject(&mut self, ctx: &str) -> Result<BusSubject, Diag> {
        let tok = self.peek_token().clone();
        match tok.kind {
            // Literal-string subjects (`subscribe "log.**" as h of
            // type T;`) remain accepted because the log namespace
            // lotus relies on wildcard publish + runtime-computed
            // subject strings, and the topic-decl form has no
            // equivalent at v1. The topic form is preferred for
            // simple 1:1 subject-payload bindings; literal subjects
            // stay for wildcard / dynamic cases.
            TokenKind::StringLit(s) => {
                self.bump();
                Ok(BusSubject::Literal {
                    subject: s,
                    span: tok.span,
                })
            }
            TokenKind::Ident(_) => {
                // A7 (G16): admit `alias::Foo` (qualified path) so
                // cross-seed subscribe / publish over an imported
                // lib's topic decl parses. Single-segment paths
                // remain `BusSubject::Topic(Ident)` so the existing
                // desugar pass handles them unchanged.
                let qn = self.parse_qualified_name()?;
                if qn.segments.len() == 1 {
                    Ok(BusSubject::Topic(qn.segments.into_iter().next().unwrap()))
                } else {
                    Ok(BusSubject::QualifiedTopic(qn))
                }
            }
            other => Err(Diag::parse(
                tok.span,
                format!(
                    "expected subject string or topic name after `{}`, got {:?}",
                    ctx, other
                ),
            )),
        }
    }

    /// `as` is not a reserved keyword in our token set. The grammar
    /// uses it in import aliases and bus subscriptions. We accept
    /// the identifier `as` here.
    fn expect_kw_as(&mut self) -> Result<(), Diag> {
        match self.peek().clone() {
            TokenKind::Ident(name) if name == "as" => {
                self.bump();
                Ok(())
            }
            _ => Err(Diag::parse(
                self.peek_token().span,
                "expected `as`",
            )),
        }
    }

    fn peek_is_kw_as(&self) -> bool {
        matches!(self.peek(), TokenKind::Ident(name) if name == "as")
    }

    fn parse_lifecycle_decl(&mut self) -> Result<LifecycleDecl, Diag> {
        let kw_tok = self.bump();
        let kind = match kw_tok.kind {
            TokenKind::Ident(kw) if kw == "birth" => LifecycleKind::Birth,
            TokenKind::Ident(kw) if kw == "accept" => LifecycleKind::Accept,
            TokenKind::Ident(kw) if kw == "release" => LifecycleKind::Release,
            TokenKind::Ident(kw) if kw == "run" => LifecycleKind::Run,
            TokenKind::Ident(kw) if kw == "drain" => LifecycleKind::Drain,
            TokenKind::Ident(kw) if kw == "dissolve" => LifecycleKind::Dissolve,
            _ => unreachable!(),
        };
        let params = self.parse_paren_params()?;
        let ret = if self.eat(&TokenKind::Arrow) {
            Some(self.parse_type_expr()?)
        } else {
            None
        };
        let body = self.parse_block()?;
        Ok(LifecycleDecl {
            kind,
            params,
            ret,
            unbounded: false,
            bounded_by: None,
            span: kw_tok.span.merge(body.span),
            body,
            id: NodeId::NONE,
            synthesized: false,
        })
    }

    fn parse_paren_params(&mut self) -> Result<Vec<Param>, Diag> {
        if !self.eat(&TokenKind::LParen) {
            return Ok(Vec::new());
        }
        let mut params = Vec::new();
        if !self.at(&TokenKind::RParen) {
            params.push(self.parse_param()?);
            while self.eat(&TokenKind::Comma) {
                params.push(self.parse_param()?);
            }
        }
        self.expect(TokenKind::RParen, ")")?;
        Ok(params)
    }

    fn parse_param(&mut self) -> Result<Param, Diag> {
        // GH #265: `@secret name: T` — taint the parameter.
        let mut secret = false;
        if matches!(self.peek(), TokenKind::At)
            && matches!(self.peek_at(1), TokenKind::Ident(s) if s == "secret")
        {
            self.bump();
            self.bump();
            secret = true;
        }
        let name = self.expect_decl_name("parameter name")?;
        self.refuse_optional_mark(&name, "a parameter")?;
        self.expect(TokenKind::Colon, ":")?;
        let ty = self.parse_type_expr()?;
        let default = if self.eat(&TokenKind::Eq) {
            Some(self.parse_expr()?)
        } else {
            None
        };
        let span = name.span.merge(ty.span());
        Ok(Param {
            doc: crate::ast::Doc::NONE,
            name,
            ty,
            default,
            secret,
            span,
        })
    }

    /// F.61: the removed `mode NAME` member, told apart by the name and
    /// what may follow it (`(`, `->` or the body's `{`; a locus member
    /// never otherwise begins with an identifier `mode`).
    fn at_removed_mode_decl(&self) -> bool {
        matches!(self.peek(), TokenKind::Ident(s) if s == "mode")
            && matches!(self.peek_at(1), TokenKind::Ident(_))
            && matches!(self.peek_at(2), TokenKind::LParen | TokenKind::Arrow | TokenKind::LBrace)
    }

    /// F.61: report the removed `mode NAME(…)` at the word `mode`, naming
    /// the `fn` to write, then turn the word into `fn` in place (and give a
    /// mode written without its parameter list an empty one) so the member
    /// parses on as that `fn` and nothing after it reports again.
    fn refuse_removed_mode_decl(&mut self) {
        let span = self.peek_token().span;
        let name = match self.peek_at(1) {
            TokenKind::Ident(s) => s.clone(),
            _ => unreachable!("at_removed_mode_decl"),
        };
        self.diags.push(Diag::parse(
            span,
            format!(
                "locus modes were removed in 0.38: write `fn {name}(...)` \
                 (a mode compiled as an ordinary method; spec/decisions.md F.61)"
            ),
        ));
        self.tokens[self.pos].kind = TokenKind::Fn;
        if !matches!(self.peek_at(2), TokenKind::LParen) {
            let at = self.tokens[self.pos + 1].span;
            self.tokens.insert(self.pos + 2, Token::new(TokenKind::RParen, at));
            self.tokens.insert(self.pos + 2, Token::new(TokenKind::LParen, at));
        }
    }

    fn parse_failure_decl(&mut self) -> Result<FailureDecl, Diag> {
        let kw = self.expect_word("on_failure")?;
        let params = self.parse_paren_params()?;
        let body = self.parse_block()?;
        Ok(FailureDecl {
            params,
            span: kw.span.merge(body.span),
            body,
            id: NodeId::NONE,
        })
    }

    fn parse_closure_decl(&mut self) -> Result<ClosureDecl, Diag> {
        let kw = self.expect_word("closure")?;
        let name = self.expect_ident("closure name")?;
        self.expect(TokenKind::LBrace, "{")?;
        // v1.x-VIOLATE (F.27): the assertion is optional. If the
        // body opens with a clause leader (epoch /
        // persists_through / resets_on / captures), there is no
        // assertion. Otherwise the first item is an assertion.
        // Typecheck (not parse) enforces "assertion required
        // unless epoch inline".
        let assertion = if self.at_closure_clause_leader() {
            None
        } else {
            Some(self.parse_closure_assertion()?)
        };
        let mut clauses = Vec::new();
        while !self.at(&TokenKind::RBrace) && !matches!(self.peek(), TokenKind::Eof) {
            clauses.push(self.parse_closure_clause()?);
        }
        let close = self.expect(TokenKind::RBrace, "}")?;
        // A closure has one epoch. `ClosureDecl::epoch` is the one
        // rule every reader applies (the last clause, dissolve by
        // default); refusing a second clause here is what makes
        // "the last clause" and "any clause" the same thing at
        // every site (F.40 phase 0).
        let epochs = clauses
            .iter()
            .filter(|c| matches!(c, ClosureClause::Epoch(_)))
            .count();
        if epochs > 1 {
            return Err(Diag::parse(
                kw.span.merge(close.span),
                format!(
                    "closure `{}` declares {epochs} `epoch` clauses; a closure has one epoch",
                    name.name
                ),
            ));
        }
        Ok(ClosureDecl {
            name,
            assertion,
            clauses,
            span: kw.span.merge(close.span),
            id: NodeId::NONE,
        })
    }

    /// True when peek begins a closure-clause production
    /// (`epoch`, `persists_through`, `resets_on`, or the
    /// contextual `captures`) OR is the body's closing brace
    /// (empty body — assertion-less). Used by parse_closure_decl
    /// to decide whether the first body item is an assertion or
    /// not. Typecheck (not parse) enforces "assertion required
    /// unless epoch inline".
    fn at_closure_clause_leader(&self) -> bool {
        // The clause words are contextual: `epoch` leads a clause when
        // an epoch spec (a name) follows it, the three event / field
        // lists when their `(` does.
        match self.peek() {
            TokenKind::RBrace => true,
            TokenKind::Ident(s) if s == "epoch" => {
                matches!(self.peek_at(1), TokenKind::Ident(_))
            }
            TokenKind::Ident(s)
                if s == "persists_through"
                    || s == "resets_on"
                    || s == "resets_per_epoch" =>
            {
                matches!(self.peek_at(1), TokenKind::LParen)
            }
            TokenKind::Ident(s) if s == "captures" => true,
            _ => false,
        }
    }

    fn parse_closure_assertion(&mut self) -> Result<ClosureAssertion, Diag> {
        let left = self.parse_expr()?;
        // Either ~~ or the contextual `approx` ident-keyword.
        // `approx` is intentionally NOT a lexer-level keyword
        // (it lexes as Ident) so `fn approx(...)` is admissible
        // outside closure bodies; here we recognize it by name.
        let approx_kw = matches!(
            self.peek(),
            TokenKind::Ident(s) if s == "approx"
        );
        if approx_kw {
            self.bump();
        } else if !self.eat(&TokenKind::TildeTilde) {
            return Err(Diag::parse(
                self.peek_token().span,
                "expected `~~` or `approx` in closure assertion",
            ));
        }
        let right = self.parse_expr()?;
        // `within` is the contextual tolerance-keyword. Same
        // rationale as `approx`.
        let within_kw = matches!(
            self.peek(),
            TokenKind::Ident(s) if s == "within"
        );
        if !within_kw {
            return Err(Diag::parse(
                self.peek_token().span,
                "expected `within` after closure-assertion right-hand side",
            ));
        }
        self.bump();
        let tolerance = self.parse_expr()?;
        let semi = self.expect(TokenKind::Semi, ";")?;
        Ok(ClosureAssertion {
            span: left.span().merge(semi.span),
            left,
            right,
            tolerance,
        })
    }

    fn parse_closure_clause(&mut self) -> Result<ClosureClause, Diag> {
        match self.peek().clone() {
            TokenKind::Ident(kw) if kw == "epoch" => {
                self.bump();
                let spec = self.parse_epoch_spec()?;
                self.expect(TokenKind::Semi, ";")?;
                Ok(ClosureClause::Epoch(spec))
            }
            TokenKind::Ident(kw) if kw == "persists_through" => {
                let kw = self.bump();
                let names = self.parse_paren_recovery_event_list()?;
                let semi = self.expect(TokenKind::Semi, ";")?;
                Ok(ClosureClause::PersistsThrough(RecoveryEvents { names, span: kw.span.merge(semi.span) }))
            }
            TokenKind::Ident(kw) if kw == "resets_on" => {
                let kw = self.bump();
                let names = self.parse_paren_recovery_event_list()?;
                let semi = self.expect(TokenKind::Semi, ";")?;
                Ok(ClosureClause::ResetsOn(RecoveryEvents { names, span: kw.span.merge(semi.span) }))
            }
            // v1.x-WINDOWED (F.34): `resets_per_epoch(f1, f2, ...);`
            // names locus fields to zero AFTER assertion eval at a
            // `duration(N)` boundary. Typecheck verifies the
            // closure has `epoch duration(...)` and each field is
            // a numeric field on the enclosing locus.
            TokenKind::Ident(kw) if kw == "resets_per_epoch" => {
                self.bump();
                self.expect(TokenKind::LParen, "(")?;
                let mut names = Vec::new();
                if !self.at(&TokenKind::RParen) {
                    names.push(self.expect_ident("field name")?);
                    while self.eat(&TokenKind::Comma) {
                        names.push(self.expect_ident("field name")?);
                    }
                }
                self.expect(TokenKind::RParen, ")")?;
                self.expect(TokenKind::Semi, ";")?;
                Ok(ClosureClause::ResetsPerEpoch(names))
            }
            // v1.x-VIOLATE (F.27): `captures: f1, f2, ... ;`
            // Contextual — only recognized inside a closure body
            // by peek matching on the Ident name.
            TokenKind::Ident(s) if s == "captures" => {
                self.bump(); // consume `captures` ident
                self.expect(TokenKind::Colon, ":")?;
                let mut names = Vec::new();
                names.push(self.expect_ident("captured field name")?);
                while self.eat(&TokenKind::Comma) {
                    names.push(self.expect_ident("captured field name")?);
                }
                self.expect(TokenKind::Semi, ";")?;
                Ok(ClosureClause::Captures(names))
            }
            other => Err(Diag::parse(
                self.peek_token().span,
                format!("expected closure clause, got {:?}", other),
            )),
        }
    }

    fn parse_epoch_spec(&mut self) -> Result<EpochSpec, Diag> {
        match self.peek().clone() {
            TokenKind::Ident(s) if s == "tick" => {
                self.bump();
                Ok(EpochSpec::Tick)
            }
            TokenKind::Ident(s) if s == "explicit" => {
                self.bump();
                Ok(EpochSpec::Explicit)
            }
            // v1.x-VIOLATE (F.27): `epoch inline` — pull-only,
            // fires only via `violate NAME;`. Contextual ident.
            TokenKind::Ident(s) if s == "inline" => {
                self.bump();
                Ok(EpochSpec::Inline)
            }
            TokenKind::Ident(kw) if kw == "birth" => {
                self.bump();
                Ok(EpochSpec::Birth)
            }
            TokenKind::Ident(kw) if kw == "dissolve" => {
                self.bump();
                Ok(EpochSpec::Dissolve)
            }
            TokenKind::Ident(s) if s == "duration" => {
                self.bump();
                self.expect(TokenKind::LParen, "(")?;
                let e = self.parse_expr()?;
                self.expect(TokenKind::RParen, ")")?;
                Ok(EpochSpec::Duration(e))
            }
            other => Err(Diag::parse(
                self.peek_token().span,
                format!("expected epoch spec, got {:?}", other),
            )),
        }
    }

    /// Parses a comma-separated paren list of recovery-event
    /// names. The closure clauses `persists_through(...)` and
    /// `resets_on(...)` take these names as bare keywords per
    /// the spec example `persists_through(restart_in_place,
    /// quarantine);` — each event spelling is a contextual
    /// keyword, so it arrives as a plain identifier. Each name is
    /// typed here, once: the event it is when it is in the
    /// alphabet ([`RecoveryEvent`]), and the name as written
    /// either way, which the check refuses at its span when it
    /// is not (F.40 phase 4, W3).
    fn parse_paren_recovery_event_list(&mut self) -> Result<Vec<RecoveryEventName>, Diag> {
        self.expect(TokenKind::LParen, "(")?;
        let mut names = Vec::new();
        if !self.at(&TokenKind::RParen) {
            names.push(self.parse_recovery_event_name()?);
            while self.eat(&TokenKind::Comma) {
                names.push(self.parse_recovery_event_name()?);
            }
        }
        self.expect(TokenKind::RParen, ")")?;
        Ok(names)
    }

    fn parse_recovery_event_name(&mut self) -> Result<RecoveryEventName, Diag> {
        let name = self.expect_ident("recovery event name")?;
        Ok(RecoveryEventName { event: RecoveryEvent::named(&name.name), name })
    }

    fn parse_type_decl(&mut self) -> Result<TypeDecl, Diag> {
        let kw = self.expect(TokenKind::Type, "type")?;
        let name = self.expect_decl_name("type name")?;
        // GH #834: remember where the parameter list opened. Which of
        // the three forms this is only becomes known after the `=`,
        // and two of them (struct, enum) are templates that keep
        // their parameters — so the one that has none, the alias,
        // has to report back HERE, at the `<`, rather than at the
        // token it happens to be reading when it finds out.
        let lt_span = if self.at(&TokenKind::Lt) {
            Some(self.peek_token().span)
        } else {
            None
        };
        let generics = self.parse_generic_params_opt()?;

        // Three forms:
        //   type X = type_expr ;
        //   type X { struct_fields }
        //   type X = enum { variants } ;
        if self.eat(&TokenKind::Eq) {
            // alias or enum. `enum` is a *contextual* keyword: it
            // lexes as an ordinary identifier, so the split has to
            // compare the spelling. `eat` compares discriminants
            // only, so `eat(&Ident("enum"))` matched every
            // identifier — `type Thing = Int;` was swallowed by the
            // enum branch, which then demanded `{` and reported
            // "expected {, got Semi" at the `;`. That made the
            // alias form unwritable even though the grammar, the
            // AST (`TypeDeclBody::Alias`) and every downstream pass
            // carry it (GH #759).
            if matches!(self.peek(), TokenKind::Ident(s) if s == "enum") {
                self.bump();
                self.expect(TokenKind::LBrace, "{")?;
                let mut variants = Vec::new();
                if !self.at(&TokenKind::RBrace) {
                    variants.push(self.parse_enum_variant()?);
                    while self.eat(&TokenKind::Comma) {
                        if self.at(&TokenKind::RBrace) {
                            break;
                        }
                        variants.push(self.parse_enum_variant()?);
                    }
                }
                let close = self.expect(TokenKind::RBrace, "}")?;
                self.expect(TokenKind::Semi, ";")?;
                if !generics.is_empty() {
                    if let Some(t) = variants.iter().find_map(|v| v.template.as_ref()) {
                        return Err(Diag::parse(
                            t.span,
                            format!(
                                "`{}` is generic, and a generic enum's variant takes no `@display` yet: its holes' \
                                 types differ per argument",
                                name.name
                            ),
                        ));
                    }
                }
                return Ok(TypeDecl {
                    doc: crate::ast::Doc::NONE,
                    display: None,
                    name,
                    generics,
                    body: TypeDeclBody::Enum(variants),
                    span: kw.span.merge(close.span),
                    id: NodeId::NONE,
                    synthetic: false,
                    positional: false,
                    template: None,
                });
            }
            // alias. It is the one `type` form that takes no generic
            // parameters (`spec/grammar.ebnf` `type_decl`): codegen
            // monomorphizes struct and enum templates only, and an
            // alias declares no type of its own to monomorphize.
            // `type Twin<T> = Pair<T>;` used to parse, stay nominal
            // through `resolve_alias_targets` (which has no single
            // target to expand), and surface as a mismatch between
            // two monomorph names — "expected `Twin_Int`, got
            // `Pair_Int`" — which names neither the rule nor the fix
            // (GH #834). Refusing it here also keeps the shape away
            // from resolve, check, codegen and `hale fmt`, none of
            // which have anything to say about it.
            //
            // GH #1076: or a scalar of the unit dialect. Its kind word
            // (`quantity`, `point`, `distinct`) is contextual, matched
            // by spelling as `enum` is, and only when a type follows
            // it: `type P = point;` still aliases a type named `point`.
            let kind = match self.peek() {
                TokenKind::Ident(s) if starts_type_expr(self.peek_at(1)) => match s.as_str() {
                    "quantity" => Some(ScalarKind::Quantity),
                    "point" => Some(ScalarKind::Point),
                    "distinct" => Some(ScalarKind::Distinct),
                    _ => None,
                },
                _ => None,
            };
            if let Some(lt) = lt_span {
                return Err(Diag::parse(
                    lt,
                    if kind.is_some() {
                        "a scalar type takes no generic parameters"
                    } else {
                        "generic type aliases are not supported; write the \
                         concrete alias `type Name = Pair<Int>;`"
                    },
                ));
            }
            if kind.is_some() {
                self.bump();
            }
            let ty = self.parse_type_expr()?;
            self.refuse_member_tag(kind.is_none(), false)?;
            // GH #1530 step 1: a set type, `type S = A | B | C;`. Untagged:
            // each member is a named type and is its own discriminant, so
            // the set is an enum whose variants are named for their
            // members (`A(A)`), marked as members.
            if kind.is_none() && self.at(&TokenKind::Pipe) {
                let mut members = vec![ty];
                while self.eat(&TokenKind::Pipe) {
                    members.push(self.parse_type_expr()?);
                    self.refuse_member_tag(true, true)?;
                }
                let end = self.expect(TokenKind::Semi, ";")?.span;
                let mut variants = Vec::new();
                for m in members {
                    let TypeExpr::Named { path, generic_args, span } = &m else {
                        return Err(Diag::parse(
                            m.span(),
                            "a set's member is a named type the program declares (`type S = A | B;`): it is its \
                             own discriminant, so a primitive, a list, a tuple or a function type cannot be one; \
                             declare a struct that holds the value",
                        ));
                    };
                    if !generic_args.is_empty() {
                        return Err(Diag::parse(
                            *span,
                            "a set's member is a named type without type arguments: declare `type A = Pair<Int>;` \
                             and name `A`",
                        ));
                    }
                    let last = path.segments.last().expect("a path has a segment").clone();
                    variants.push(EnumVariant {
                        doc: crate::ast::Doc::NONE,
                        name: last,
                        fields: vec![m.clone()],
                        class: None,
                        span: *span,
                        member: true,
                        template: None,
                        tag: None,
                    });
                }
                return Ok(TypeDecl {
                    doc: crate::ast::Doc::NONE,
                    display: None,
                    name,
                    generics,
                    body: TypeDeclBody::Enum(variants),
                    span: kw.span.merge(end),
                    id: NodeId::NONE,
                    synthetic: false,
                    positional: false,
                    template: None,
                });
            }
            // The denomination, `in UNIT` / `in 100ms` / `in 100 ms`.
            let denom = if self.at(&TokenKind::In) {
                let in_tok = self.bump();
                let (multiple, unit) = match self.peek() {
                    TokenKind::Ident(_) => (1, None),
                    _ => self.parse_unit_magnitude("denomination's multiple")?,
                };
                let unit = match unit {
                    Some(u) => u,
                    None => self.expect_ident("denomination unit")?,
                };
                Some(Denomination { multiple, span: in_tok.span.merge(unit.span), unit })
            } else {
                None
            };
            let clauses = if self.at(&TokenKind::LBrace) {
                Some(self.parse_scalar_clauses()?)
            } else {
                None
            };
            let is_scalar = kind.is_some() || denom.is_some() || clauses.is_some();
            // A clause block closes the declaration as a struct's
            // body does; the `;` after it is optional.
            let end = match &clauses {
                Some((_, close)) if !self.at(&TokenKind::Semi) => *close,
                _ => self.expect(TokenKind::Semi, ";")?.span,
            };
            if is_scalar {
                return Ok(TypeDecl {
                    doc: crate::ast::Doc::NONE,
                    display: None,
                    name,
                    generics,
                    body: TypeDeclBody::Scalar(ScalarDecl {
                        kind,
                        base: ty,
                        denom,
                        clauses: clauses.map(|(c, _)| c).unwrap_or_default(),
                    }),
                    span: kw.span.merge(end),
                    id: NodeId::NONE,
                    synthetic: false,
                    positional: false,
                    template: None,
                });
            }
            Ok(TypeDecl {
                doc: crate::ast::Doc::NONE,
                display: None,
                name,
                generics,
                body: TypeDeclBody::Alias(ty),
                span: kw.span.merge(end),
                id: NodeId::NONE,
                synthetic: false,
                positional: false,
                template: None,
            })
        } else {
            // struct form: type X { fields }
            self.expect(TokenKind::LBrace, "{")?;
            let mut fields = Vec::new();
            while !self.at(&TokenKind::RBrace) && !matches!(self.peek(), TokenKind::Eof) {
                fields.push(self.parse_struct_field()?);
            }
            let fields = synthesize_optional_flags(fields)?;
            let close = self.expect(TokenKind::RBrace, "}")?;
            Ok(TypeDecl {
                doc: crate::ast::Doc::NONE,
                display: None,
                name,
                generics,
                body: TypeDeclBody::Struct(fields),
                span: kw.span.merge(close.span),
                id: NodeId::NONE,
                synthetic: false,
                positional: false,
                template: None,
            })
        }
    }

    /// GH #1076: a scalar's `{ clause; ... }` block, each clause at most
    /// once. Returns the clauses and the closing brace's span. The
    /// clause names are words of this block only.
    fn parse_scalar_clauses(&mut self) -> Result<(Vec<ScalarClause>, Span), Diag> {
        self.expect(TokenKind::LBrace, "{")?;
        let mut clauses: Vec<ScalarClause> = Vec::new();
        while !self.at(&TokenKind::RBrace) {
            let name_tok = self.peek_token().clone();
            let name = match &name_tok.kind {
                TokenKind::Ident(s) if matches!(s.as_str(), "range" | "round" | "origin") => {
                    s.clone()
                }
                TokenKind::Ident(s) => {
                    return Err(Diag::parse(
                        name_tok.span,
                        format!(
                            "unknown scalar clause `{s}`: the clauses are `range`, \
                             `round` and `origin`"
                        ),
                    ));
                }
                other => {
                    return Err(Diag::parse(
                        name_tok.span,
                        format!(
                            "expected a scalar clause (`range`, `round` or `origin`), \
                             got {other:?}"
                        ),
                    ));
                }
            };
            self.bump();
            self.expect(TokenKind::Colon, ":")?;
            let clause = match name.as_str() {
                "range" => match self.parse_expr()? {
                    Expr::Range { lo, hi, inclusive, span } => ScalarClause::Range {
                        lo: *lo,
                        hi: *hi,
                        inclusive,
                        span: name_tok.span.merge(span),
                    },
                    other => {
                        return Err(Diag::parse(
                            other.span(),
                            "a `range` clause is a range, `lo..hi` or `lo..=hi`",
                        ));
                    }
                },
                "round" => {
                    let policy = self.expect_ident("rounding policy")?;
                    ScalarClause::Round { span: name_tok.span.merge(policy.span), policy }
                }
                _ => {
                    let negative = self.eat(&TokenKind::Minus);
                    let tok = self.peek_token().clone();
                    let suffix = |s: &str| {
                        let end = tok.span.end.as_usize();
                        Ident::new(s, Span::new(end - s.len(), end))
                    };
                    let (n, unit) = match &tok.kind {
                        TokenKind::IntLit(n) => (*n, None),
                        TokenKind::QuantityLit(n, s) => (
                            i64::try_from(*n).map_err(|_| {
                                Diag::parse(tok.span, "an `origin` is at most `Int`'s max (9223372036854775807)")
                            })?,
                            Some(suffix(s)),
                        ),
                        other => {
                            return Err(Diag::parse(
                                tok.span,
                                format!(
                                    "an `origin` is an integer and its unit \
                                     (`273_150 mK`), got {other:?}"
                                ),
                            ));
                        }
                    };
                    self.bump();
                    let unit = match unit {
                        Some(u) => u,
                        None => self.expect_ident("origin unit")?,
                    };
                    ScalarClause::Origin {
                        value: if negative { -n } else { n },
                        span: name_tok.span.merge(unit.span),
                        unit,
                    }
                }
            };
            if clauses.iter().any(|c| c.name() == clause.name()) {
                return Err(Diag::parse(
                    name_tok.span,
                    format!("the `{name}` clause appears twice; a scalar states each clause once"),
                ));
            }
            clauses.push(clause);
            self.expect(TokenKind::Semi, ";")?;
        }
        let close = self.expect(TokenKind::RBrace, "}")?;
        Ok((clauses, close.span))
    }

    fn parse_struct_field(&mut self) -> Result<StructField, Diag> {
        // v1.x-8: admit framework keywords as field names —
        // `type Cmd { run: fn(); birth: fn(); }` should parse.
        // Mirrors expect_member_name's post-dot admittance —
        // inside a struct-decl body the parsing position is
        // unambiguous, so reserving these words at field-name
        // position would just block useful patterns.
        let name = self.expect_member_name("field name")?;
        // GH #1951 item 3 (F.52): `x?: T` is an optional field, `x` beside
        // a synthesized presence flag `has_x` (`synthesize_optional_flags`)
        let question = self.at(&TokenKind::Question).then(|| self.bump().span);
        self.expect(TokenKind::Colon, ":")?;
        let ty = self.parse_type_expr()?;
        // `x?: T clearable`: a PATCH field, `null` its clear flag `clear_x`
        let clearable_span = self.at_word("clearable").then(|| self.bump().span);
        let clearable = clearable_span.is_some();
        if let (Some(at), None) = (clearable_span, question) {
            return Err(Diag::parse(
                at,
                format!(
                    "`clearable` marks an optional field: write `{}?: … clearable;` \
                     (an optional field's `null` then clears it)",
                    name.name
                ),
            ));
        }
        // `indexed_by <field>`: the field is a wire map keyed by its
        // elements' `<field>` (the slot clause's spelling and rules)
        let indexed_by = if self.eat_word("indexed_by") {
            Some(self.expect_ident("field name after `indexed_by`")?)
        } else {
            None
        };
        // `-> <field>`: a map of scalars, each element crossing as that
        // field's value alone
        let map_value = if indexed_by.is_some() && self.eat(&TokenKind::Arrow) {
            Some(self.expect_ident("field name after `->`")?)
        } else {
            None
        };
        let default = if self.eat(&TokenKind::Eq) {
            Some(self.parse_expr()?)
        } else {
            None
        };
        // Optional Go-style metadata tag: a backtick string after the
        // field. The backtick lexer is shared with time literals (which
        // only appear in expression position); in field-declaration
        // position it's a tag, and we keep its raw body verbatim.
        let tag_span = self.peek_token().span;
        let tag = if matches!(self.peek(), TokenKind::TimeLit(_)) {
            match self.bump().kind {
                TokenKind::TimeLit(body) => Some(body),
                _ => unreachable!("peeked TimeLit"),
            }
        } else {
            None
        };
        // GH #1948: a tag written before the default stopped at the `=`
        // with "expected ;, got Eq".
        if let (Some(body), None, true) = (&tag, &default, self.at(&TokenKind::Eq)) {
            let eq = self.peek_token().span;
            return Err(Diag::parse(
                eq,
                format!(
                    "write the default before the tag: `{}: … = <default> `{}`;` \
                     (a field's tag is the last thing before its `;`)",
                    name.name, body
                ),
            )
            .with_related(tag_span, "the tag, written before the default"));
        }
        if self.at_word("clearable") && question.is_some() {
            return Err(Diag::parse(
                self.peek_token().span,
                format!("write `clearable` right after the type: `{}?: <type> clearable …;`", name.name),
            ));
        }
        let semi = self.expect(TokenKind::Semi, ";")?;
        Ok(StructField {
            doc: crate::ast::Doc::NONE,
            span: name.span.merge(semi.span),
            name,
            ty,
            default,
            tag,
            indexed_by,
            map_value,
            optional: match question {
                Some(_) => FieldOptional::Declared { clearable },
                None => FieldOptional::No,
            },
        })
    }

    /// GH #1951 item 5: a backtick tag after a set's member (or after an
    /// alias's type) is refused here, where it was written. A member is
    /// its own discriminant and crosses the codecs named for its type, so
    /// it has no wire name to rename and no catch-all to be; a variant of
    /// a declared enum takes a tag (`type S = enum { A(A) `json:"a"` };`).
    fn refuse_member_tag(&mut self, set_or_alias: bool, in_set: bool) -> Result<(), Diag> {
        if !set_or_alias || !matches!(self.peek(), TokenKind::TimeLit(_)) {
            return Ok(());
        }
        let at = self.peek_token().span;
        let set = in_set || matches!(self.peek_at(1), TokenKind::Pipe);
        Err(Diag::parse(
            at,
            if set {
                "a set's member takes no tag: it is its own discriminant and crosses the codecs named for its \
                 type, so it has no wire name to rename and is no catch-all; to rename one, declare an enum \
                 whose variant holds it (`type S = enum { A(A) `json:\"a\"`, B(B) };`)"
            } else {
                "an alias takes no tag: a metadata tag follows a record's field or an enum's variant"
            },
        ))
    }

    /// RFC #2035: `("...")` after `@display`, the template parsed.
    fn parse_display_args(&mut self, at: Span) -> Result<DisplayTemplate, Diag> {
        self.expect(TokenKind::LParen, "(")?;
        let tok = self.bump();
        let TokenKind::StringLit(text) = tok.kind else {
            return Err(Diag::parse(
                tok.span,
                "`@display` takes one string literal, the template (`@display(\"{x}, {y}\")`)",
            ));
        };
        let close = self.expect(TokenKind::RParen, ")")?;
        crate::display::parse_template(&text, at.merge(close.span), tok.span)
    }

    fn parse_enum_variant(&mut self) -> Result<EnumVariant, Diag> {
        // RFC #2035: `@display("...")` before the variant, how a value of it
        // renders (its holes name the payload by position: `{0}`).
        let template = if self.at(&TokenKind::At) && matches!(self.peek_at(1), TokenKind::Ident(s) if s == "display") {
            let at = self.bump();
            self.bump(); // `display`
            Some(self.parse_display_args(at.span)?)
        } else {
            None
        };
        // `@not_found Missing`: the variant's error class (spec/api.md §
        // Error classes), any word here; the checker names the classes.
        let class = if self.at(&TokenKind::At) {
            let at = self.bump();
            let mut word = self.expect_ident("error class")?;
            word.span = at.span.merge(word.span);
            Some(word)
        } else {
            None
        };
        let name = self.expect_ident("variant name")?;
        let mut fields = Vec::new();
        if self.eat(&TokenKind::LParen) {
            if !self.at(&TokenKind::RParen) {
                fields.push(self.parse_type_expr()?);
                while self.eat(&TokenKind::Comma) {
                    fields.push(self.parse_type_expr()?);
                }
            }
            self.expect(TokenKind::RParen, ")")?;
        }
        // GH #1951 item 5: an optional metadata tag after the values, as
        // after a struct field (``Sell `json:"sell"` ``); the backtick
        // string is a tag in this position, never a time literal
        let tag = if matches!(self.peek(), TokenKind::TimeLit(_)) {
            match self.bump().kind {
                TokenKind::TimeLit(body) => Some(body),
                _ => unreachable!("peeked TimeLit"),
            }
        } else {
            None
        };
        let span = name.span;
        if let Some(t) = &template {
            if let Some(d) = crate::display::variant_hole_refusal(t, &name.name, fields.len()) {
                return Err(d);
            }
        }
        Ok(EnumVariant { doc: crate::ast::Doc::NONE, name, fields, class, span, member: false, tag, template })
    }

    fn parse_generic_params_opt(&mut self) -> Result<Vec<GenericParam>, Diag> {
        if !self.at(&TokenKind::Lt) {
            return Ok(Vec::new());
        }
        self.bump();
        let mut params = Vec::new();
        params.push(self.parse_generic_param()?);
        while self.eat(&TokenKind::Comma) {
            params.push(self.parse_generic_param()?);
        }
        self.expect_gt_or_split_shr()?;
        Ok(params)
    }

    fn parse_generic_param(&mut self) -> Result<GenericParam, Diag> {
        let name = self.expect_decl_name("generic param name")?;
        let bound = if self.eat(&TokenKind::Colon) {
            Some(self.parse_type_expr()?)
        } else {
            None
        };
        let span = name.span;
        Ok(GenericParam { name, bound, span })
    }

    fn parse_const_decl(&mut self) -> Result<ConstDecl, Diag> {
        let kw = self.expect(TokenKind::Const, "const")?;
        let name = self.expect_decl_name("const name")?;
        // Friction sweep 2026-10-12: `const X = 1;` — a literal's type
        // is the const's type, so the annotation may be left out there;
        // any other initializer still states it, and the error says so
        // (it used to read "expected :, got Eq").
        let annotated = if self.at(&TokenKind::Eq) {
            None
        } else {
            self.expect(TokenKind::Colon, ":")?;
            Some(self.parse_type_expr()?)
        };
        self.expect(TokenKind::Eq, "=")?;
        let value = self.parse_expr()?;
        let ty = match annotated {
            Some(ty) => ty,
            None => match literal_prim(&value) {
                Some(prim) => TypeExpr::Primitive(prim, value.span()),
                None => {
                    return Err(Diag::parse(
                        value.span(),
                        format!(
                            "`const {n}` needs its type written: only a \
                             literal's type is inferred (`const {n} = 3;`, \
                             `const {n} = \"x\";`); write `const {n}: T = …;`",
                            n = name.name
                        ),
                    ));
                }
            },
        };
        let semi = self.expect(TokenKind::Semi, ";")?;
        Ok(ConstDecl {
            doc: crate::ast::Doc::NONE,
            span: kw.span.merge(semi.span),
            name,
            ty,
            value,
            id: NodeId::NONE,
        })
    }

    /// `free` is true for a TOP-LEVEL fn and false for a locus member —
    /// see GH #863 and [`Parser::reject_builtin_call_form_as_fn`].
    fn parse_fn_decl(&mut self, free: bool) -> Result<FnDecl, Diag> {
        self.parse_fn_decl_with_ffi(None, free)
    }

    /// Stage-1 FFI: when `ffi` is `Some(_)`, the fn declaration
    /// terminates with `;` instead of a `{ ... }` body. A
    /// synthesized empty `Block` is stored so downstream consumers
    /// (typecheck, codegen) can keep the existing `body: Block`
    /// shape; they branch on `fd.ffi.is_some()` to take the FFI
    /// code paths. Fallible markers are rejected on FFI fns —
    /// failure crosses the C-ABI boundary as an error sentinel,
    /// not via Hale's fallible channel.
    fn parse_fn_decl_with_ffi(
        &mut self,
        ffi: Option<FfiAnnotation>,
        free: bool,
    ) -> Result<FnDecl, Diag> {
        let kw = self.expect(TokenKind::Fn, "fn")?;
        let name = self.expect_decl_name("function name")?;
        // GH #863: before the body parses, so a recursive call in it
        // — and every later call site — recovers as an ordinary call
        // instead of being claimed by the builtin a second time.
        if free {
            self.reject_builtin_call_form_as_fn(&name);
            self.reject_recovery_word_as_free_fn(&name);
        }
        let generics = self.parse_generic_params_opt()?;
        self.expect(TokenKind::LParen, "(")?;
        let mut params = Vec::new();
        if !self.at(&TokenKind::RParen) {
            params.push(self.parse_param()?);
            while self.eat(&TokenKind::Comma) {
                params.push(self.parse_param()?);
            }
        }
        self.expect(TokenKind::RParen, ")")?;
        let ret = if self.eat(&TokenKind::Arrow) {
            Some(self.parse_type_expr()?)
        } else {
            None
        };
        // v1.x-FORM-1: optional `fallible(T)` marker between
        // return type and body. The keyword is contextual —
        // recognized only here, as a bare ident named "fallible"
        // followed immediately by `(`. Outside this position,
        // `fallible` is an ordinary ident.
        let fallible = self.parse_fallible_marker_opt()?;
        if let Some(ffi_marker) = &ffi {
            if !generics.is_empty() {
                return Err(Diag::parse(
                    ffi_marker.span,
                    "`@ffi` fn must not be generic — the C-ABI boundary \
                     is monomorphic",
                ));
            }
            if let Some(fallible_ty) = &fallible {
                return Err(Diag::parse(
                    fallible_ty.span(),
                    "`@ffi` fn must not be `fallible(...)` — C functions \
                     return an error sentinel, the Hale wrapper above \
                     translates to `fallible(E)` if needed",
                ));
            }
            let semi = self.expect(
                TokenKind::Semi,
                "; (an `@ffi` fn declaration has no body)",
            )?;
            // Synthesize an empty block so downstream consumers
            // keep the existing `body: Block` shape. The block's
            // span points at the trailing `;` of the declaration.
            let body = Block {
                stmts: Vec::new(),
                tail: None,
                span: semi.span,
            };
            return Ok(FnDecl {
                doc: crate::ast::Doc::NONE,
                name,
                generics,
                params,
                ret,
                fallible,
                ffi,
                export: false,
                unbounded: false,
                bounded_by: None,
                                rpc: None,
                vectorize: None,
                budget: None,
                hot: false,
                effects: Vec::new(),
                quantities: Vec::new(),
                decorators: Vec::new(),
                span: kw.span.merge(semi.span),
                body,
                id: NodeId::NONE,
            });
        }
        // Push/pop fallible-body context around the body so
        // `fail <expr>;` is recognized inside (and only inside)
        // a fallible fn's body.
        let prev_fallible = self.in_fallible_body;
        self.in_fallible_body = fallible.is_some();
        let body = self.parse_block()?;
        self.in_fallible_body = prev_fallible;
        Ok(FnDecl {
            doc: crate::ast::Doc::NONE,
            name,
            generics,
            params,
            ret,
            fallible,
            ffi,
            export: false,
            unbounded: false,
            bounded_by: None,
                        rpc: None,
            vectorize: None,
            budget: None,
            hot: false,
            effects: Vec::new(),
            quantities: Vec::new(),
            decorators: Vec::new(),
            span: kw.span.merge(body.span),
            body,
            id: NodeId::NONE,
        })
    }

    /// v1.x-FORM-1: contextual `fallible(T)` marker after a fn's
    /// return type. Returns the payload TypeExpr when present.
    fn parse_fallible_marker_opt(&mut self) -> Result<Option<TypeExpr>, Diag> {
        let is_fallible = matches!(
            self.peek(),
            TokenKind::Ident(s) if s == "fallible"
        );
        if !is_fallible {
            return Ok(None);
        }
        // Must be followed immediately by `(` — otherwise the
        // ident is just a stray identifier and not a marker.
        if !matches!(self.peek_at(1), TokenKind::LParen) {
            return Ok(None);
        }
        self.bump(); // consume `fallible`
        self.expect(TokenKind::LParen, "(")?;
        let payload_ty = self.parse_type_expr()?;
        self.expect(TokenKind::RParen, ")")?;
        Ok(Some(payload_ty))
    }

    // === type expressions ================================

    fn parse_type_expr(&mut self) -> Result<TypeExpr, Diag> {
        let ty = self.parse_type_expr_inner()?;
        // F.52 (GH #1951 item 3): optionality is a record field's, never a
        // type's. `T?` has no meaning anywhere a type is written.
        if self.at(&TokenKind::Question) {
            return Err(Diag::parse(
                self.peek_token().span,
                "Hale has no optional type `T?`: optionality belongs to a record field, `x?: T` in a \
                 `type`, and absence in a computation is `fallible(E)` (spec/decisions.md F.52)",
            ));
        }
        Ok(ty)
    }

    fn parse_type_expr_inner(&mut self) -> Result<TypeExpr, Diag> {
        let start = self.peek_token().span;
        match self.peek() {
            // Primitive type names are predefined identifiers; the
            // parser recognizes the canonical PascalCase spellings
            // and produces TypeExpr::Primitive. Lowercase / other
            // names fall through to the named-type path.
            TokenKind::Ident(name) if PRIMITIVE_TYPE_NAMES.contains(&name.as_str()) => {
                let prim = primitive_from_name(name).expect("prim_type lookup");
                self.bump();
                // `Decimal<S>`: the scale is part of the type, an integer
                // literal from 0 to 18. Plain `Decimal` is `Decimal<9>`.
                if prim == PrimType::DECIMAL && self.at(&TokenKind::Lt) {
                    self.bump();
                    let at = self.peek_token().span;
                    let scale = match self.peek() {
                        TokenKind::IntLit(n) => {
                            let n = *n;
                            self.bump();
                            n
                        }
                        _ => {
                            return Err(Diag::parse(
                                at,
                                "`Decimal<S>`: the scale `S` is an integer literal from 0 to 18".to_string(),
                            ))
                        }
                    };
                    let max = crate::decimal_literal::MAX_SCALE;
                    if !(0..=i64::from(max)).contains(&scale) {
                        return Err(Diag::parse(
                            at,
                            format!(
                                "`Decimal<{scale}>`: a Decimal's scale is from 0 to {max} (an i128 mantissa \
                                 at scale {max} still holds twenty integer digits)"
                            ),
                        ));
                    }
                    let close = self.expect_gt_or_split_shr()?;
                    return Ok(TypeExpr::Primitive(PrimType::Decimal(scale as u8), start.merge(close.span)));
                }
                Ok(TypeExpr::Primitive(prim, start))
            }
            // F.55: `perspective(P)` named a perspective slot's type;
            // perspectives were removed, and the form is told so.
            TokenKind::Ident(kw) if kw == "perspective" && matches!(self.peek_at(1), TokenKind::LParen) => {
                Err(removed_perspective(self.peek_token().span, "`perspective(P)`"))
            }
            // The projection-class words are contextual: in type
            // position they are the projection type when a `<` follows.
            TokenKind::Ident(kw)
                if matches!(kw.as_str(), "rich" | "chunked" | "recognition")
                    && matches!(self.peek_at(1), TokenKind::Lt) =>
            {
                let class_tok = self.bump();
                let class = match class_tok.kind {
                    TokenKind::Ident(kw) if kw == "rich" => ProjectionClass::Rich,
                    TokenKind::Ident(kw) if kw == "chunked" => ProjectionClass::Chunked,
                    // v1.x-3: `Recognition<T>` as a *type expression*
                    // (in a signature, not a locus annotation) carries
                    // no sub-mode commitment — the allocator choice
                    // lives at the locus declaration site, not the
                    // type use site. Use None here.
                    TokenKind::Ident(kw) if kw == "recognition" => ProjectionClass::Recognition(None),
                    _ => unreachable!(),
                };
                self.expect(TokenKind::Lt, "<")?;
                let inner = self.parse_type_expr()?;
                let close = self.expect_gt_or_split_shr()?;
                Ok(TypeExpr::Projection {
                    class,
                    inner: Box::new(inner),
                    span: class_tok.span.merge(close.span),
                })
            }
            TokenKind::LBracket => {
                let lb = self.bump();
                let elem = self.parse_type_expr()?;
                let size = if self.eat(&TokenKind::Semi) {
                    Some(self.parse_expr()?)
                } else {
                    None
                };
                let rb = self.expect(TokenKind::RBracket, "]")?;
                Ok(TypeExpr::Array {
                    elem: Box::new(elem),
                    size,
                    span: lb.span.merge(rb.span),
                })
            }
            TokenKind::LParen => {
                let lp = self.bump();
                let mut elems = Vec::new();
                if !self.at(&TokenKind::RParen) {
                    elems.push(self.parse_type_expr()?);
                    while self.eat(&TokenKind::Comma) {
                        elems.push(self.parse_type_expr()?);
                    }
                }
                let rp = self.expect(TokenKind::RParen, ")")?;
                let span = lp.span.merge(rp.span);
                if elems.len() == 1 {
                    Ok(elems.pop().unwrap())
                } else {
                    Ok(TypeExpr::Tuple(elems, span))
                }
            }
            // `bounded[T; N]` — contextual keyword: only an ident
            // named `bounded` directly followed by `[` in type
            // position. Capacity must be a positive int literal
            // (part of the type, like `[T; N]`).
            TokenKind::Ident(name)
                if name == "bounded"
                    && matches!(
                        self.peek_at(1),
                        TokenKind::LBracket
                    ) =>
            {
                let kw = self.bump();
                self.expect(TokenKind::LBracket, "[")?;
                let elem = self.parse_type_expr()?;
                self.expect(TokenKind::Semi, ";")?;
                let cap_tok_span = self.peek_token().span;
                let cap = match self.parse_expr()? {
                    Expr::Literal(Literal::Int(n), _) if n > 0 => n as u64,
                    _ => {
                        return Err(Diag::parse(
                            cap_tok_span,
                            "bounded[T; N]: capacity must be a positive \
                             integer literal"
                                .to_string(),
                        ));
                    }
                };
                let rb = self.expect(TokenKind::RBracket, "]")?;
                Ok(TypeExpr::Bounded {
                    elem: Box::new(elem),
                    cap,
                    span: kw.span.merge(rb.span),
                })
            }
            TokenKind::Ident(_) => {
                let qn = self.parse_qualified_name()?;
                let mut generic_args = Vec::new();
                let mut span = qn.span;
                if self.at(&TokenKind::Lt) {
                    self.bump();
                    generic_args.push(self.parse_type_expr()?);
                    while self.eat(&TokenKind::Comma) {
                        generic_args.push(self.parse_type_expr()?);
                    }
                    let gt = self.expect_gt_or_split_shr()?;
                    span = span.merge(gt.span);
                }
                Ok(TypeExpr::Named {
                    path: qn,
                    generic_args,
                    span,
                })
            }
            // m80: function-pointer type — `fn(T1, T2) -> R` or
            // `fn(T1, T2)` for void-returning. Parses as a
            // TypeExpr::Function the codegen layer maps to
            // CodegenTy::FnPtr.
            TokenKind::Fn => {
                let kw = self.bump();
                self.expect(TokenKind::LParen, "(")?;
                let mut params = Vec::new();
                if !self.at(&TokenKind::RParen) {
                    params.push(self.parse_type_expr()?);
                    while self.eat(&TokenKind::Comma) {
                        params.push(self.parse_type_expr()?);
                    }
                }
                let rp = self.expect(TokenKind::RParen, ")")?;
                let mut span = kw.span.merge(rp.span);
                let ret = if self.eat(&TokenKind::Arrow) {
                    let r = self.parse_type_expr()?;
                    span = span.merge(r.span());
                    Some(Box::new(r))
                } else {
                    None
                };
                Ok(TypeExpr::Function { params, ret, span })
            }
            other => Err(Diag::parse(
                self.peek_token().span,
                format!("expected type expression, got {:?}", other),
            )),
        }
    }

    fn parse_qualified_name(&mut self) -> Result<QualifiedName, Diag> {
        let first = self.expect_ident("name")?;
        let mut span = first.span;
        let mut segments = vec![first];
        while self.eat(&TokenKind::ColonColon) {
            let next = self.expect_member_name("name after `::`")?;
            span = span.merge(next.span);
            segments.push(next);
        }
        Ok(QualifiedName { segments, span })
    }

    // === blocks / statements / expressions ===============

    fn parse_block(&mut self) -> Result<Block, Diag> {
        let lb = self.expect(TokenKind::LBrace, "{")?;
        let mut stmts = Vec::new();
        let mut tail: Option<Box<Expr>> = None;
        while !self.at(&TokenKind::RBrace) && !matches!(self.peek(), TokenKind::Eof) {
            if let Some(t) = self.parse_block_item(&mut stmts)? {
                tail = Some(Box::new(t));
                break;
            }
        }
        let rb = self.expect(TokenKind::RBrace, "}")?;
        Ok(Block {
            stmts,
            tail,
            span: lb.span.merge(rb.span),
        })
    }

    /// Parse a single item inside a block. Pushes the result onto
    /// `stmts` if it's a statement, or returns the trailing
    /// expression when an expression-led item ends without `;`
    /// immediately before the closing `}`. Keyword-led items
    /// (let / if / match / loops / control flow / nested blocks /
    /// recovery) always parse as statements — using `if` / `match`
    /// in tail position is spelled `let x = if ...` at the
    /// outer let.
    fn parse_block_item(
        &mut self,
        stmts: &mut Vec<Stmt>,
    ) -> Result<Option<Expr>, Diag> {
        // v1.x-FORM-1: `fail <expr>;` inside a fallible fn body.
        // The keyword is contextual — only triggers when the
        // parser is in a fallible-body scope. Outside that
        // scope, leading-statement `fail` Ident falls through
        // to expression parsing (so `fail();` is a call,
        // `let fail = 0;` is a binding, etc.).
        if self.in_fallible_body && self.peek_is_fail_kw() {
            stmts.push(self.parse_fail_stmt()?);
            return Ok(None);
        }
        // v1.x-VIOLATE (F.27): `violate NAME [with EXPR];`. The
        // keyword is contextual at the statement-leading
        // position. We accept it at parse-time anywhere a
        // statement is legal; typecheck enforces the rejection
        // contexts (free fn, on_failure body). This means
        // `let violate = 0;` and `violate();` (call expr) still
        // work — the violate-stmt only triggers when the *next*
        // token after `violate` is a bare ident-then-`;`/`with`,
        // distinguishing it from a function call. See
        // peek_is_violate_stmt for the disambiguation rule.
        if self.peek_is_violate_stmt() {
            stmts.push(self.parse_violate_stmt()?);
            return Ok(None);
        }
        // F.55: `reperspective self.<field> as <Impl>;` re-pointed a
        // perspective slot; it was removed with perspectives and has no
        // replacement. Only the statement form (followed by `self`) is
        // told so; `reperspective` is a name everywhere.
        if matches!(self.peek(), TokenKind::Ident(s) if s == "reperspective")
            && matches!(self.peek_at(1), TokenKind::KwSelf)
        {
            return Err(removed_perspective(self.peek_token().span, "`reperspective`"));
        }
        // WS3.2 (2026-06-11): a *trailing* `if` (immediately before
        // the block's `}`, with no `;`) becomes the block's tail
        // expression *when it is value-producing* — i.e. every arm
        // (then, else, and any `else if`) ends in a tail expression.
        // That makes `{ if c { a } else { b } }` yield the arm value
        // rather than `()`, matching docs/basics "if is an
        // expression," without hoisting it into a `let x = if ...`.
        //
        // The value-producing guard is essential: a side-effect
        // `if` (`if c { foo(); }`, no else, or arms with no tail)
        // stays a `Stmt::If`. Routing those through `Expr::If` would
        // make codegen's `lower_if_expr` lower a tail-less arm via
        // `lower_block_as_expr`, which errors "block used as
        // expression has no trailing expression" — and since every
        // program bundles the stdlib (full of side-effect trailing
        // ifs), that would break all compilation. (`match` keeps the
        // old statement-only behavior — see WS3.2 note.)
        // GH #1995 E3: an `if let` link follows the same rule, as the
        // match it is.
        if matches!(self.peek(), TokenKind::If) {
            let chain = self.parse_if_chain()?;
            if self.at(&TokenKind::RBrace) && chain.value_producing() {
                return Ok(Some(chain.realize(true).into_expr()));
            }
            stmts.push(chain.realize(false).into_stmt());
            return Ok(None);
        }
        match self.peek() {
            TokenKind::Let
            | TokenKind::Match
            | TokenKind::While
            | TokenKind::For
            | TokenKind::Return
            | TokenKind::Break
            | TokenKind::Continue
            | TokenKind::LBrace => {
                stmts.push(self.parse_stmt()?);
                Ok(None)
            }
            _ if self.at_contextual_stmt() => {
                stmts.push(self.parse_stmt()?);
                Ok(None)
            }
            _ => self.parse_expr_or_tail(stmts),
        }
    }

    /// True when peek is a statement led by a contextual keyword:
    /// `yield;` / `terminate;` (the word, then `;`) or a recovery
    /// statement (`restart(c);`, `bubble(err);` — the word, then
    /// `(`). Anywhere else the words are names: `let yield_count`,
    /// `self.restart`, a local `epoch`, a free fn `run()`.
    fn at_contextual_stmt(&self) -> bool {
        match self.peek() {
            TokenKind::Ident(s) if s == "yield" || s == "terminate" => {
                matches!(self.peek_at(1), TokenKind::Semi)
            }
            TokenKind::Ident(s) if RecoveryOp::from_word(s).is_some() => {
                matches!(self.peek_at(1), TokenKind::LParen)
            }
            _ => false,
        }
    }

    /// True when peek is the contextual `fail` keyword in
    /// statement-leading position. Used by parse_block_item to
    /// recognize `fail <expr>;` inside a fallible fn body.
    fn peek_is_fail_kw(&self) -> bool {
        matches!(self.peek(), TokenKind::Ident(s) if s == "fail")
    }

    /// v1.x-FORM-1: `fail <expr>;`. Symmetric to `return` but
    /// exits via the error path of the enclosing fallible fn.
    /// Only reachable inside a fallible-body scope; the caller
    /// (parse_block_item) gates that.
    fn parse_fail_stmt(&mut self) -> Result<Stmt, Diag> {
        let kw = self.bump(); // consume `fail` Ident
        let value = self.parse_expr()?;
        let semi = self.expect(TokenKind::Semi, ";")?;
        Ok(Stmt::Fail {
            value,
            span: kw.span.merge(semi.span),
        })
    }

    /// True when peek is the contextual `violate` keyword at
    /// statement-leading position AND the lookahead disambiguates
    /// it from a function call. The violate-stmt grammar is
    /// `violate IDENT (`with` EXPR)? ;` — so after `violate` we
    /// require an Ident followed by either `;` (no payload) or
    /// `with` (payload). Otherwise we fall through to expression
    /// parsing so `violate();`, `violate.foo`, `let x = violate;`
    /// etc. still work.
    fn peek_is_violate_stmt(&self) -> bool {
        if !matches!(self.peek(), TokenKind::Ident(s) if s == "violate") {
            return false;
        }
        if !matches!(self.peek_at(1), TokenKind::Ident(_)) {
            return false;
        }
        match self.peek_at(2) {
            TokenKind::Semi => true,
            TokenKind::Ident(s) if s == "with" => true,
            _ => false,
        }
    }

    /// v1.x-VIOLATE (F.27): `violate NAME [with EXPR];`.
    /// Statement-level, divergent. The closure-name lookup and
    /// rejection-context enforcement happen at typecheck.
    fn parse_violate_stmt(&mut self) -> Result<Stmt, Diag> {
        let kw = self.bump(); // consume `violate` Ident
        let name = self.expect_ident("closure name after `violate`")?;
        let payload = if matches!(self.peek(), TokenKind::Ident(s) if s == "with") {
            self.bump(); // consume `with`
            Some(self.parse_expr()?)
        } else {
            None
        };
        let semi = self.expect(TokenKind::Semi, ";")?;
        Ok(Stmt::Violate {
            name,
            payload,
            span: kw.span.merge(semi.span),
        })
    }

    fn parse_stmt(&mut self) -> Result<Stmt, Diag> {
        match self.peek() {
            TokenKind::Let => self.parse_let_stmt(),
            TokenKind::If => Ok(self.parse_if_chain()?.realize(false).into_stmt()),
            TokenKind::Match => {
                let s = self.parse_match_stmt()?;
                Ok(Stmt::Match(s))
            }
            TokenKind::While => self.parse_while_stmt(),
            TokenKind::For => self.parse_for_stmt(),
            TokenKind::Return => {
                let kw = self.bump();
                let value = if !self.at(&TokenKind::Semi) {
                    Some(self.parse_expr()?)
                } else {
                    None
                };
                let semi = self.expect(TokenKind::Semi, ";")?;
                Ok(Stmt::Return(value, kw.span.merge(semi.span)))
            }
            TokenKind::Break => {
                let kw = self.bump();
                let semi = self.expect(TokenKind::Semi, ";")?;
                Ok(Stmt::Break(kw.span.merge(semi.span)))
            }
            TokenKind::Continue => {
                let kw = self.bump();
                let semi = self.expect(TokenKind::Semi, ";")?;
                Ok(Stmt::Continue(kw.span.merge(semi.span)))
            }
            TokenKind::Ident(kw) if kw == "yield" && self.at_contextual_stmt() => {
                let kw = self.bump();
                let semi = self.expect(TokenKind::Semi, ";")?;
                Ok(Stmt::Yield(kw.span.merge(semi.span)))
            }
            TokenKind::Ident(kw) if kw == "terminate" && self.at_contextual_stmt() => {
                let kw = self.bump();
                let semi = self.expect(TokenKind::Semi, ";")?;
                Ok(Stmt::Terminate(kw.span.merge(semi.span)))
            }
            TokenKind::LBrace => Ok(Stmt::Block(self.parse_block()?)),
            // Recovery primitives. m55: per The Design, the
            // vocabulary is restart / restart_in_place /
            // quarantine / bubble + reorganize. drain and
            // dissolve are lifecycle methods only — using them
            // here would overlap with bubble(err).
            TokenKind::Ident(_) if self.at_contextual_stmt() => {
                self.parse_recovery_stmt()
            }
            // Expression-led items go through parse_block_item /
            // parse_expr_or_tail at the call site so they can become
            // a trailing-tail expression instead of a stmt. Reaching
            // this fallthrough means parse_stmt was called with an
            // expression-led peek, which the dispatcher should have
            // routed elsewhere.
            other => Err(Diag::parse(
                self.peek_token().span,
                format!(
                    "internal: parse_stmt called with non-statement token {:?}",
                    other
                ),
            )),
        }
    }

    fn parse_let_stmt(&mut self) -> Result<Stmt, Diag> {
        let kw = self.expect(TokenKind::Let, "let")?;
        let is_mut = self.eat(&TokenKind::Mut);
        // GH #1995 E3: `let PATTERN = e else { … };` and `let PATTERN =
        // e;` with a pattern that is not a name or a flat tuple of names.
        if self.let_is_pattern_led() {
            let pattern = self.parse_arm_pattern()?;
            if self.at(&TokenKind::Colon) {
                return Err(Diag::parse(
                    self.peek_token().span,
                    "a `let` with a pattern takes no type: the pattern is matched against the value's own type"
                        .to_string(),
                ));
            }
            self.expect(TokenKind::Eq, "=")?;
            let value = self.parse_expr()?;
            return self.finish_pattern_let(kw.span, is_mut, pattern, None, value);
        }
        // Tuple destructure form: `let (a, b) = expr;`.
        if self.at(&TokenKind::LParen) {
            self.bump();
            let mut names = vec![self.expect_decl_name("variable name")?];
            while self.eat(&TokenKind::Comma) {
                if self.at(&TokenKind::RParen) {
                    break;
                }
                names.push(self.expect_decl_name("variable name")?);
            }
            let rp = self.expect(TokenKind::RParen, ")")?;
            let ty = if self.eat(&TokenKind::Colon) {
                Some(self.parse_type_expr()?)
            } else {
                None
            };
            self.expect(TokenKind::Eq, "=")?;
            let value = self.parse_expr()?;
            if self.at(&TokenKind::Else) {
                let span = names[0].span.merge(rp.span);
                let elems = names.into_iter().map(name_pattern).collect();
                return self.finish_pattern_let(kw.span, is_mut, Pattern::Tuple(elems, span), ty, value);
            }
            let semi = self.expect(TokenKind::Semi, ";")?;
            return Ok(Stmt::LetTuple {
                is_mut,
                names,
                ty,
                value,
                span: kw.span.merge(semi.span),
                id: NodeId::NONE,
            });
        }
        let name = self.expect_decl_name("variable name")?;
        self.refuse_optional_mark(&name, "a local")?;
        let ty = if self.eat(&TokenKind::Colon) {
            Some(self.parse_type_expr()?)
        } else {
            None
        };
        self.expect(TokenKind::Eq, "=")?;
        let value = self.parse_expr()?;
        if self.at(&TokenKind::Else) {
            return self.finish_pattern_let(kw.span, is_mut, name_pattern(name), ty, value);
        }
        let semi = self.expect(TokenKind::Semi, ";")?;
        Ok(Stmt::Let {
            is_mut,
            name,
            ty,
            value,
            span: kw.span.merge(semi.span),
            id: NodeId::NONE,
        })
    }

    /// After `let [mut]`: does a pattern follow that is not a name (`let
    /// x`) or a flat tuple of names (`let (a, b)`), the two forms a
    /// `let` always took? A constructor (`Side::Other(raw)`, `Book(b)`),
    /// a literal, or a tuple with anything but names in it.
    fn let_is_pattern_led(&self) -> bool {
        match self.peek() {
            TokenKind::Ident(_) => matches!(self.peek_at(1), TokenKind::ColonColon | TokenKind::LParen),
            // GH #2069: `let .Variant(x) = e else { … };`
            TokenKind::Dot => true,
            TokenKind::IntLit(_)
            | TokenKind::FloatLit(_)
            | TokenKind::DecimalLit(_)
            | TokenKind::QuantityLit(..)
            | TokenKind::StringLit(_)
            | TokenKind::True
            | TokenKind::False
            | TokenKind::Nil => true,
            TokenKind::LParen => {
                // `(` name { `,` name } [ `,` ] `)` is the tuple form
                let mut i = 1;
                loop {
                    let name = matches!(self.peek_at(i), TokenKind::Ident(_)) || self.peek_at(i).keyword_lexeme().is_some();
                    if !name {
                        return true;
                    }
                    i += 1;
                    match self.peek_at(i) {
                        TokenKind::RParen => return false,
                        TokenKind::Comma if matches!(self.peek_at(i + 1), TokenKind::RParen) => return false,
                        TokenKind::Comma => i += 1,
                        _ => return true,
                    }
                }
            }
            _ => false,
        }
    }

    /// GH #1995 E3: a `let` of a pattern, with or without `else`, after
    /// its value: the `else` block if there is one, then `;`. Desugared
    /// here to the match it means, binding the pattern's names in the
    /// enclosing block (spec/semantics.md, "`if let` and `let … else`"
    /// under `match`):
    ///
    /// ```text
    /// let P = e else { B };   one name x:  let x = match e { P -> x, _ -> { B } };
    ///                         names a, b:  let (a, b) = match e { P -> (a, b), _ -> { B } };
    ///                         no name:     match e { P -> { }, _ -> { B } }
    /// let P = e;              the same with no `_` arm
    /// ```
    ///
    /// The match carries its form, so the check holds the `else` block
    /// to F.48's judgment (it must leave) and words a pattern `let` that
    /// can fail to match as "add `else { … }`".
    fn finish_pattern_let(
        &mut self,
        kw: Span,
        is_mut: bool,
        pattern: Pattern,
        ty: Option<TypeExpr>,
        value: Expr,
    ) -> Result<Stmt, Diag> {
        let else_block = if self.eat(&TokenKind::Else) { Some(self.parse_block()?) } else { None };
        let semi = self.expect(TokenKind::Semi, ";")?;
        let span = kw.merge(semi.span);
        let names = pattern_binders(&pattern);
        let form = if else_block.is_some() { MatchForm::LetElse } else { MatchForm::Let };
        let pattern_span = pattern.span();
        let bound = match names.as_slice() {
            [] => None,
            [one] => Some(Expr::Ident(one.clone())),
            many => Some(Expr::Tuple(many.iter().cloned().map(Expr::Ident).collect(), pattern_span)),
        };
        let mut arms = vec![MatchArm {
            pattern,
            guard: None,
            body: match &bound {
                Some(e) => MatchArmBody::Expr(e.clone()),
                None => MatchArmBody::Block(Block { stmts: Vec::new(), tail: None, span: pattern_span }),
            },
            span: pattern_span,
        }];
        if let Some(b) = else_block {
            arms.push(MatchArm { pattern: Pattern::Wildcard(b.span), guard: None, span: b.span, body: MatchArmBody::Block(b) });
        }
        let m = MatchStmt { scrutinee: value, arms, span, form };
        Ok(match bound {
            None => Stmt::Match(m),
            Some(Expr::Ident(_)) => Stmt::Let {
                is_mut,
                name: names.into_iter().next().expect("one name"),
                ty,
                value: Expr::Match(Box::new(m)),
                span,
                id: NodeId::NONE,
            },
            Some(_) => Stmt::LetTuple { is_mut, names, ty, value: Expr::Match(Box::new(m)), span, id: NodeId::NONE },
        })
    }

    /// An `if` chain, each link a plain `if` or an `if let` (GH #1995
    /// E3), as parsed. [`IfLink::realize`] makes it the statement or the
    /// value it is used as; a chain with no `if let` realizes as the
    /// `IfStmt` this always parsed.
    fn parse_if_chain(&mut self) -> Result<IfLink, Diag> {
        let kw = self.expect(TokenKind::If, "if")?;
        let head = if self.eat(&TokenKind::Let) {
            let pattern = self.parse_arm_pattern()?;
            self.expect(TokenKind::Eq, "=")?;
            let scrutinee = self.parse_expr()?;
            IfHead::Let { pattern, scrutinee }
        } else {
            IfHead::Cond(self.parse_expr()?)
        };
        let then_block = self.parse_block()?;
        let else_branch = if self.eat(&TokenKind::Else) {
            if self.at(&TokenKind::If) {
                Some(IfElse::Link(Box::new(self.parse_if_chain()?)))
            } else {
                Some(IfElse::Block(self.parse_block()?))
            }
        } else {
            None
        };
        let span_end = match &else_branch {
            Some(IfElse::Block(blk)) => blk.span,
            Some(IfElse::Link(link)) => link.span,
            None => then_block.span,
        };
        Ok(IfLink {
            head,
            then_block,
            else_branch,
            span: kw.span.merge(span_end),
        })
    }

    fn parse_match_stmt(&mut self) -> Result<MatchStmt, Diag> {
        let kw = self.expect(TokenKind::Match, "match")?;
        // Scrutinee-less form: `match { cond -> a, else -> b }`.
        //
        // First-match-wins over guards, which the AST has always been
        // able to express (`MatchArm::guard`) — you just had to
        // supply a scrutinee you then ignored and write `_ if` on
        // every arm. That is a `cond`, and it comes up wherever
        // dispatch is a ladder of tests rather than a shape match:
        // HTTP routing, protocol dispatch, tiered fallbacks.
        //
        // Pure sugar. It desugars HERE into exactly what the ignored
        // scrutinee spelling produced, so typecheck, codegen, the
        // model and every judgment see the match they already saw,
        // and nothing downstream learns a new form.
        //
        // `match {` is unambiguous in practice: matching ON a block
        // expression is pathological, nothing in the corpus does it,
        // and it stays writable as `match (…) { … }`.
        let cond_form = self.at(&TokenKind::LBrace);
        let scrutinee = if cond_form {
            Expr::Literal(Literal::Bool(true), kw.span)
        } else {
            self.parse_expr()?
        };
        self.expect(TokenKind::LBrace, "{")?;
        let mut arms = Vec::new();
        if !self.at(&TokenKind::RBrace) {
            arms.push(self.parse_arm(cond_form)?);
            while self.eat(&TokenKind::Comma) {
                if self.at(&TokenKind::RBrace) {
                    break;
                }
                arms.push(self.parse_arm(cond_form)?);
            }
        }
        let close = self.expect(TokenKind::RBrace, "}")?;
        Ok(MatchStmt {
            scrutinee,
            arms,
            span: kw.span.merge(close.span),
            form: MatchForm::Match,
        })
    }

    fn parse_arm(&mut self, cond_form: bool) -> Result<MatchArm, Diag> {
        if cond_form {
            self.parse_cond_match_arm()
        } else {
            self.parse_match_arm()
        }
    }

    /// One arm of the scrutinee-less form: `<cond> -> body` or
    /// `else -> body`. Lowered to the guarded arm it is sugar for,
    /// so everything downstream sees an ordinary match.
    fn parse_cond_match_arm(&mut self) -> Result<MatchArm, Diag> {
        let start = self.peek_token().span;
        let guard = if self.eat(&TokenKind::Else) {
            // The catch-all. `_` with no guard is exactly what an
            // ignored-scrutinee `_ ->` arm was.
            None
        } else {
            Some(self.parse_expr()?)
        };
        self.expect(TokenKind::Arrow, "->")?;
        let body = if self.at(&TokenKind::LBrace) {
            MatchArmBody::Block(self.parse_block()?)
        } else {
            let e = self.parse_expr()?;
            self.eat(&TokenKind::Semi);
            MatchArmBody::Expr(e)
        };
        let span = match &body {
            MatchArmBody::Expr(e) => e.span(),
            MatchArmBody::Block(b) => b.span,
        };
        Ok(MatchArm {
            pattern: Pattern::Wildcard(start),
            guard,
            body,
            span,
        })
    }

    fn parse_match_arm(&mut self) -> Result<MatchArm, Diag> {
        // GH #1995 E2: `A | B | C -> …`, an arm of alternatives. A
        // pattern is not an expression, so this `|` is never the bitwise
        // operator: the guard after `if` and the body after `->` are
        // expressions, parsed as such, where `x | y` is the operator.
        let pattern = self.parse_arm_pattern()?;
        let guard = if self.eat(&TokenKind::If) {
            Some(self.parse_expr()?)
        } else {
            None
        };
        self.expect(TokenKind::Arrow, "->")?;
        let body = if self.at(&TokenKind::LBrace) {
            MatchArmBody::Block(self.parse_block()?)
        } else {
            let e = self.parse_expr()?;
            self.eat(&TokenKind::Semi);
            MatchArmBody::Expr(e)
        };
        let span = match &body {
            MatchArmBody::Expr(e) => e.span(),
            MatchArmBody::Block(b) => b.span,
        };
        Ok(MatchArm {
            pattern,
            guard,
            body,
            span,
        })
    }

    /// An arm's whole pattern: one pattern, or two or more alternatives
    /// separated by `|` (GH #1995 E2). Also the pattern of an `if let`
    /// and a pattern `let` (E3), which take any arm's pattern.
    fn parse_arm_pattern(&mut self) -> Result<Pattern, Diag> {
        let first = self.parse_pattern()?;
        if !self.at(&TokenKind::Pipe) {
            return Ok(first);
        }
        let mut alts = vec![first];
        while self.eat(&TokenKind::Pipe) {
            alts.push(self.parse_pattern()?);
        }
        let span = alts[0].span().merge(alts[alts.len() - 1].span());
        Ok(Pattern::Or(alts, span))
    }

    /// A pattern inside a tuple pattern or a variant's values. An
    /// or-pattern is a whole arm's, never one of these (GH #1995 E2:
    /// "top level only", as the flat-pattern rule is), so a `|` after
    /// one is refused here, where it is written.
    fn parse_inner_pattern(&mut self) -> Result<Pattern, Diag> {
        let p = self.parse_pattern()?;
        if self.at(&TokenKind::Pipe) {
            let bar = self.peek_token().span;
            return Err(Diag::parse(
                bar,
                "`|` separates the alternatives of a whole match arm, and is not written inside a tuple or a \
                 variant's values: write each alternative in full, `E::A(1) | E::A(2) -> …`, not `E::A(1 | 2)`"
                    .to_string(),
            ));
        }
        Ok(p)
    }

    fn parse_pattern(&mut self) -> Result<Pattern, Diag> {
        let span = self.peek_token().span;
        match self.peek().clone() {
            TokenKind::IntLit(n) => {
                self.bump();
                Ok(Pattern::Literal(Literal::Int(n), span))
            }
            TokenKind::U64Lit(n) => {
                self.bump();
                Ok(Pattern::Literal(Literal::U64(n), span))
            }
            TokenKind::FloatLit(f) => {
                self.bump();
                Ok(Pattern::Literal(Literal::Float(f), span))
            }
            TokenKind::DecimalLit(s) => {
                self.bump();
                Ok(Pattern::Literal(Literal::Decimal(s), span))
            }
            TokenKind::QuantityLit(value, unit) => {
                self.bump();
                Ok(Pattern::Literal(Literal::Quantity { value, unit }, span))
            }
            TokenKind::StringLit(s) => {
                self.bump();
                Ok(Pattern::Literal(Literal::String(s), span))
            }
            TokenKind::True => {
                self.bump();
                Ok(Pattern::Literal(Literal::Bool(true), span))
            }
            TokenKind::False => {
                self.bump();
                Ok(Pattern::Literal(Literal::Bool(false), span))
            }
            TokenKind::Nil => {
                self.bump();
                Ok(Pattern::Literal(Literal::Nil, span))
            }
            TokenKind::Ident(name) if name == "_" => {
                self.bump();
                Ok(Pattern::Wildcard(span))
            }
            TokenKind::Ident(_) => {
                let path = self.parse_qualified_name()?;
                if self.eat(&TokenKind::LParen) {
                    let mut args = Vec::new();
                    if !self.at(&TokenKind::RParen) {
                        args.push(self.parse_inner_pattern()?);
                        while self.eat(&TokenKind::Comma) {
                            args.push(self.parse_inner_pattern()?);
                        }
                    }
                    let close = self.expect(TokenKind::RParen, ")")?;
                    Ok(Pattern::Constructor {
                        span: path.span.merge(close.span),
                        path,
                        args,
                    })
                } else if path.segments.len() == 1 {
                    Ok(Pattern::Binding(path.segments.into_iter().next().unwrap()))
                } else {
                    Ok(Pattern::Constructor {
                        path: path.clone(),
                        args: Vec::new(),
                        span: path.span,
                    })
                }
            }
            // GH #2069 (F.58): `.Variant`, `.Variant(p, …)`, a variant of
            // the scrutinee's enum, which the checker names.
            TokenKind::Dot => {
                let dot = self.bump();
                let variant = match self.peek().clone() {
                    TokenKind::Ident(name) if name != "_" => {
                        let t = self.bump();
                        Ident::new(name, t.span)
                    }
                    other => {
                        return Err(Diag::parse(
                            self.peek_token().span,
                            format!(
                                "expected a variant's name after `.` in a pattern (`.Variant`, `.Variant(x)`), \
                                 got {:?}",
                                other
                            ),
                        ))
                    }
                };
                if dot.span.end != variant.span.start {
                    return Err(Diag::parse(
                        dot.span.merge(variant.span),
                        format!(
                            "a variant pattern is written `.{}`, with no space after the dot",
                            variant.name
                        ),
                    ));
                }
                let mut args = Vec::new();
                let mut end = variant.span;
                if self.eat(&TokenKind::LParen) {
                    if !self.at(&TokenKind::RParen) {
                        args.push(self.parse_inner_pattern()?);
                        while self.eat(&TokenKind::Comma) {
                            args.push(self.parse_inner_pattern()?);
                        }
                    }
                    end = self.expect(TokenKind::RParen, ")")?.span;
                }
                Ok(Pattern::DotVariant { variant, args, span: dot.span.merge(end) })
            }
            TokenKind::LParen => {
                let lp = self.bump();
                let mut elems = Vec::new();
                if !self.at(&TokenKind::RParen) {
                    elems.push(self.parse_inner_pattern()?);
                    while self.eat(&TokenKind::Comma) {
                        elems.push(self.parse_inner_pattern()?);
                    }
                }
                let rp = self.expect(TokenKind::RParen, ")")?;
                Ok(Pattern::Tuple(elems, lp.span.merge(rp.span)))
            }
            other => Err(Diag::parse(
                span,
                format!("expected pattern, got {:?}", other),
            )),
        }
    }

    fn parse_while_stmt(&mut self) -> Result<Stmt, Diag> {
        let kw = self.expect(TokenKind::While, "while")?;
        let cond = self.parse_expr()?;
        let body = self.parse_block()?;
        Ok(Stmt::While {
            cond,
            span: kw.span.merge(body.span),
            body,
        })
    }

    fn parse_for_stmt(&mut self) -> Result<Stmt, Diag> {
        let kw = self.expect(TokenKind::For, "for")?;
        let name = self.expect_decl_name("loop variable")?;
        self.expect(TokenKind::In, "in")?;
        let iter = self.parse_expr()?;
        let body = self.parse_block()?;
        Ok(Stmt::For {
            name,
            iter,
            span: kw.span.merge(body.span),
            body,
            id: NodeId::NONE,
        })
    }

    fn parse_recovery_stmt(&mut self) -> Result<Stmt, Diag> {
        let kw_tok = self.bump();
        let op = match &kw_tok.kind {
            TokenKind::Ident(kw) => RecoveryOp::from_word(kw),
            _ => None,
        }
        .expect("caller checked at_contextual_stmt");
        self.expect(TokenKind::LParen, "(")?;
        let mut args = Vec::new();
        if !self.at(&TokenKind::RParen) {
            args.push(self.parse_expr()?);
            while self.eat(&TokenKind::Comma) {
                if self.at(&TokenKind::RParen) {
                    break;
                }
                args.push(self.parse_expr()?);
            }
        }
        let _rp = self.expect(TokenKind::RParen, ")")?;
        let modifier = if self.peek_is_kw_for() {
            self.bump();
            Some(RecoveryModifier::For(self.parse_expr()?))
        } else if self.peek_is_kw_until() {
            self.bump();
            Some(RecoveryModifier::Until(self.parse_expr()?))
        } else {
            None
        };
        let semi = self.expect(TokenKind::Semi, ";")?;
        Ok(Stmt::Recovery {
            op,
            args,
            modifier,
            span: kw_tok.span.merge(semi.span),
        })
    }

    fn peek_is_kw_for(&self) -> bool {
        matches!(self.peek(), TokenKind::For)
    }

    fn peek_is_kw_until(&self) -> bool {
        matches!(self.peek(), TokenKind::Ident(s) if s == "until")
    }

    /// Expression-led block-item: returns Some(expr) if the item turned
    /// out to be the block's trailing tail (no `;`, immediately before
    /// `}`); otherwise pushes a Send / Assign / Expr stmt onto `stmts`.
    fn parse_expr_or_tail(
        &mut self,
        stmts: &mut Vec<Stmt>,
    ) -> Result<Option<Expr>, Diag> {
        let expr = self.parse_expr()?;
        // A1 zero-copy write: `Topic.write(max) { binding => body }`.
        // Recognized when a `<ident>.write(<expr>)` call is immediately
        // followed by a closure-style `{ binding => ... }` block.
        if matches!(self.peek(), TokenKind::LBrace) {
            if let Expr::Call { callee, args, .. } = &expr {
                if let Expr::Field { receiver, name, .. } = callee.as_ref() {
                    if name.name == "write" && args.len() == 1 {
                        if let Expr::Ident(topic) = receiver.as_ref() {
                            let topic = topic.clone();
                            let max = Box::new(args[0].clone());
                            let call_span = expr.span();
                            return self.parse_shm_write_block(topic, max, call_span, stmts);
                        }
                    }
                }
            }
        }
        if matches!(self.peek(), TokenKind::LeftArrow) {
            self.bump();
            // Phase 3 routing keys (2026-05-25): `K <- value or X`
            // means "publish, and on no-match disposition X" —
            // the `or` attaches to the Send statement, NOT to
            // the value expression. parse_expr would greedily
            // consume `or` and wrap the value as Expr::Or; we
            // strip it back off into the Send's or_disposition
            // so the value is just the payload.
            let raw_value = self.parse_expr()?;
            let (value, or_disposition) = match raw_value {
                Expr::Or { inner, disposition, .. } => {
                    (*inner, Some(disposition))
                }
                other => (other, None),
            };
            let semi = self.expect(TokenKind::Semi, ";")?;
            stmts.push(Stmt::Send {
                span: expr.span().merge(semi.span),
                subject: expr,
                value,
                or_disposition,
                id: NodeId::NONE,
            });
            return Ok(None);
        }
        if let Some(op) = self.peek_assign_op() {
            let op_span = self.peek_token().span;
            self.bump();
            let value = self.parse_expr()?;
            let semi = self.expect(TokenKind::Semi, ";")?;
            let target = expr_to_lvalue(expr, op_span)?;
            stmts.push(Stmt::Assign {
                span: target.span.merge(semi.span),
                target,
                op,
                value,
                id: NodeId::NONE,
            });
            return Ok(None);
        }
        if self.eat(&TokenKind::Semi) {
            stmts.push(Stmt::Expr(expr));
            return Ok(None);
        }
        // An `each { ... }` chain terminal is block-shaped: like
        // `while`/`if`, it stands as a statement without a
        // trailing `;`.
        if let Expr::Call { callee, args, .. } = &expr {
            if matches!(args.as_slice(), [Expr::Block(_)])
                && matches!(
                    callee.as_ref(),
                    Expr::Field { name, .. } if name.name == "each"
                )
            {
                stmts.push(Stmt::Expr(expr));
                return Ok(None);
            }
        }
        if self.at(&TokenKind::RBrace) {
            return Ok(Some(expr));
        }
        // Neither `;` nor `}` — same error shape as the prior
        // `expect(Semi)` so error messages stay consistent.
        let _ = self.expect(TokenKind::Semi, ";")?;
        unreachable!("expect(Semi) at non-Semi non-RBrace token must error")
    }

    /// Parse the `{ binding => body }` block of an A1 zero-copy write
    /// (`Topic.write(max) { ... }`), pushing the resulting
    /// `Stmt::ShmWrite` onto `stmts`. The body parses like a normal block
    /// body (statements + an optional tail expression, which becomes the
    /// committed byte count).
    fn parse_shm_write_block(
        &mut self,
        topic: Ident,
        max: Box<Expr>,
        call_span: Span,
        stmts: &mut Vec<Stmt>,
    ) -> Result<Option<Expr>, Diag> {
        let lb = self.expect(TokenKind::LBrace, "{")?;
        let binding = self.expect_ident("write-block binding name")?;
        self.expect(TokenKind::FatArrow, "=>")?;
        let mut body_stmts = Vec::new();
        let mut tail: Option<Box<Expr>> = None;
        while !self.at(&TokenKind::RBrace) && !matches!(self.peek(), TokenKind::Eof) {
            if let Some(t) = self.parse_block_item(&mut body_stmts)? {
                tail = Some(Box::new(t));
                break;
            }
        }
        let rb = self.expect(TokenKind::RBrace, "}")?;
        // An optional trailing `;` — the construct is a statement, so
        // `Topic.write(n) { ... };` is the idiomatic spelling.
        self.eat(&TokenKind::Semi);
        let body = Block {
            stmts: body_stmts,
            tail,
            span: lb.span.merge(rb.span),
        };
        stmts.push(Stmt::ShmWrite {
            topic,
            max,
            binding,
            body,
            span: call_span.merge(rb.span),
        });
        Ok(None)
    }

    fn peek_assign_op(&self) -> Option<AssignOp> {
        Some(match self.peek() {
            TokenKind::Eq => AssignOp::Eq,
            TokenKind::PlusEq => AssignOp::PlusEq,
            TokenKind::MinusEq => AssignOp::MinusEq,
            TokenKind::StarEq => AssignOp::StarEq,
            TokenKind::SlashEq => AssignOp::SlashEq,
            TokenKind::PercentEq => AssignOp::PercentEq,
            TokenKind::AmpEq => AssignOp::AmpEq,
            TokenKind::PipeEq => AssignOp::PipeEq,
            TokenKind::CaretEq => AssignOp::CaretEq,
            _ => return None,
        })
    }

    // === expressions: Pratt parser =======================

    fn parse_expr(&mut self) -> Result<Expr, Diag> {
        let lhs = self.parse_expr_bp(0)?;
        // Range operator binds at the lowest precedence: `for i in
        // 0 .. n + 1` should parse as `0 .. (n + 1)`. v0 only
        // surfaces ranges in for-loop iterator position and as a
        // String slice's index; the typechecker / codegen rejects
        // them elsewhere. With no range, the v1.x-FORM-1
        // `or`-disposition postfix (right-associative, so `a() or
        // b() or raise` chains correctly).
        self.parse_expr_tail(lhs)
    }

    /// The expression inside an index's `[ ]`. Everything `parse_expr`
    /// takes, plus a range with an end left out (GH #1995 S1):
    /// `s[a..]`, `s[..b]`, `s[..=b]`, `s[..]`. An open range parses
    /// here and nowhere else, so a bare `3..` stays a parse error.
    ///
    /// It desugars at once to the closed form, so every later pass
    /// sees an ordinary `Expr::Range`: a missing start is the literal
    /// `0`, a missing end the literal `i64::MAX`, which the slice clamps
    /// to the receiver's length (`lotus_str_slice`, spec/semantics.md §
    /// String slicing). Spelling the end as `len(recv)` would evaluate
    /// the receiver twice; the clamp gives the same bytes with the
    /// receiver evaluated once. The synthesized literals carry
    /// zero-width spans at the `..`, and `hale fmt` (a token-stream
    /// formatter) never sees them, so the source round-trips as written.
    fn parse_index_expr(&mut self) -> Result<Expr, Diag> {
        let open_lo = matches!(self.peek(), TokenKind::DotDot | TokenKind::DotDotEq);
        if !open_lo {
            let lhs = self.parse_expr_bp(0)?;
            let ends_open = matches!(self.peek(), TokenKind::DotDot | TokenKind::DotDotEq)
                && matches!(self.peek_at(1), TokenKind::RBracket);
            if !ends_open {
                return self.parse_expr_tail(lhs);
            }
            let op = self.bump();
            let inclusive = matches!(op.kind, TokenKind::DotDotEq);
            if inclusive {
                return Err(Self::open_inclusive_range(op.span));
            }
            let hi = Self::open_range_end(op.span);
            let span = lhs.span().merge(op.span);
            return Ok(Expr::Range { lo: Box::new(lhs), hi: Box::new(hi), inclusive: false, span });
        }
        let op = self.bump();
        let inclusive = matches!(op.kind, TokenKind::DotDotEq);
        let lo = Expr::Literal(
            Literal::Int(0),
            Span { start: op.span.start, end: op.span.start },
        );
        if self.at(&TokenKind::RBracket) {
            if inclusive {
                return Err(Self::open_inclusive_range(op.span));
            }
            let hi = Self::open_range_end(op.span);
            return Ok(Expr::Range { lo: Box::new(lo), hi: Box::new(hi), inclusive: false, span: op.span });
        }
        let hi = self.parse_expr_bp(0)?;
        let span = op.span.merge(hi.span());
        Ok(Expr::Range { lo: Box::new(lo), hi: Box::new(hi), inclusive, span })
    }

    /// The end of `s[a..]`: a zero-width `i64::MAX` just past the `..`,
    /// which the slice clamps to the receiver's length.
    fn open_range_end(op: Span) -> Expr {
        Expr::Literal(Literal::Int(i64::MAX), Span { start: op.end, end: op.end })
    }

    fn open_inclusive_range(op: Span) -> Diag {
        Diag::parse(
            op,
            "`..=` needs an end to include: write `s[a..]` for the rest of the \
             string, or `s[a..=b]` with the last index (spec/semantics.md § \
             String slicing)",
        )
    }

    /// `parse_expr` past its left operand: a range, or an `or` tail.
    fn parse_expr_tail(&mut self, lhs: Expr) -> Result<Expr, Diag> {
        let inclusive = if self.eat(&TokenKind::DotDot) {
            false
        } else if self.eat(&TokenKind::DotDotEq) {
            true
        } else {
            return self.parse_or_disposition_tail(lhs);
        };
        let rhs = self.parse_expr_bp(0)?;
        let span = lhs.span().merge(rhs.span());
        Ok(Expr::Range { lo: Box::new(lhs), hi: Box::new(rhs), inclusive, span })
    }

    /// v1.x-FORM-1: `<expr> or <disposition>` postfix. Addresses
    /// a fallible call site's error. The `or` keyword is
    /// contextual — recognized in this position only (outside
    /// of it, `or` lexes and parses as an ordinary identifier).
    /// Right-associative: a chain `a() or b() or raise` parses
    /// as `a() or (b() or raise)`.
    ///
    /// `raise` is also contextual — only as the immediate RHS
    /// of `or`. Outside that position, `raise` is an ordinary
    /// identifier.
    fn parse_or_disposition_tail(&mut self, lhs: Expr) -> Result<Expr, Diag> {
        let is_or = matches!(self.peek(), TokenKind::Ident(s) if s == "or");
        if !is_or {
            return Ok(lhs);
        }
        let (disposition, end_span) = self.parse_or_disposition()?;
        let span = lhs.span().merge(end_span);
        Ok(Expr::Or {
            inner: Box::new(lhs),
            disposition,
            span,
        })
    }

    /// Parse a bare `or DISPOSITION` clause (no LHS). Caller is
    /// expected to peek for `or` first; bumps past it on entry.
    /// Returns the disposition + the span of the disposition's
    /// tail (used by the caller to merge into a wrapping span).
    /// Phase 3 routing keys (2026-05-25): `Stmt::Send` reuses this
    /// for the fallible-publish `K <- value or DISPOSITION` form
    /// on `on_unmatched: fail` topics.
    fn parse_or_disposition(&mut self) -> Result<(OrDisposition, Span), Diag> {
        self.bump(); // consume `or`
        let is_raise = matches!(self.peek(), TokenKind::Ident(s) if s == "raise");
        let is_discard = matches!(self.peek(), TokenKind::Ident(s) if s == "discard");
        let is_fail = matches!(self.peek(), TokenKind::Ident(s) if s == "fail");
        // GH #255: `wait` is contextual, same as raise/discard —
        // only recognized as the immediate RHS of `or`.
        let is_wait = matches!(self.peek(), TokenKind::Ident(s) if s == "wait");
        if is_raise {
            let raise_tok = self.bump();
            Ok((OrDisposition::Raise(raise_tok.span), raise_tok.span))
        } else if is_discard {
            let discard_tok = self.bump();
            Ok((OrDisposition::Discard(discard_tok.span), discard_tok.span))
        } else if is_wait {
            let wait_tok = self.bump();
            Ok((OrDisposition::Wait(wait_tok.span), wait_tok.span))
        } else if is_fail {
            let fail_tok = self.bump();
            let payload = self.parse_expr()?;
            let span = fail_tok.span.merge(payload.span());
            Ok((OrDisposition::Fail(Box::new(payload), span), span))
        } else {
            let parenthesized = matches!(self.peek(), TokenKind::LParen);
            let rhs = self.parse_expr()?;
            let mut rhs_span = rhs.span();
            // GH #1076 (U2, decision 6): after a narrowing, a bare
            // `clamp` or `wrap` is a policy, and a value of that name is
            // written in parentheses. The parentheses leave no node, so
            // the `or`'s span keeps the `)`: the checker reads a policy
            // only where the name ends the `or`.
            if parenthesized && matches!(rhs, Expr::Ident(_)) && self.pos > 0 {
                rhs_span = rhs_span.merge(self.tokens[self.pos - 1].span);
            }
            Ok((OrDisposition::Substitute(Box::new(rhs)), rhs_span))
        }
    }

    /// Pratt-style parse with a minimum binding power. Returns
    /// when the next operator's left binding power is less than
    /// `min_bp`.
    fn parse_expr_bp(&mut self, min_bp: u8) -> Result<Expr, Diag> {
        let mut lhs = self.parse_unary()?;

        loop {
            let op = match self.peek_binop() {
                Some(op) => op,
                None => break,
            };
            let (l_bp, r_bp) = bin_op_bp(op);
            if l_bp < min_bp {
                break;
            }
            // Non-associative ops disallow chaining at same level.
            self.bump();
            let rhs = self.parse_expr_bp(r_bp)?;
            let span = lhs.span().merge(rhs.span());
            lhs = Expr::Binary {
                op,
                left: Box::new(lhs),
                right: Box::new(rhs),
                span,
            };
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr, Diag> {
        match self.peek() {
            TokenKind::Minus => {
                let kw = self.bump();
                let operand = self.parse_unary()?;
                Ok(Expr::Unary {
                    op: UnaryOp::Neg,
                    span: kw.span.merge(operand.span()),
                    operand: Box::new(operand),
                })
            }
            TokenKind::Bang => {
                let kw = self.bump();
                let operand = self.parse_unary()?;
                Ok(Expr::Unary {
                    op: UnaryOp::Not,
                    span: kw.span.merge(operand.span()),
                    operand: Box::new(operand),
                })
            }
            TokenKind::Tilde => {
                let kw = self.bump();
                let operand = self.parse_unary()?;
                Ok(Expr::Unary {
                    op: UnaryOp::BitNot,
                    span: kw.span.merge(operand.span()),
                    operand: Box::new(operand),
                })
            }
            _ => self.parse_postfix(),
        }
    }

    /// GH #1417: the arguments of `api::serve(SURFACE, TRANSPORT, as:
    /// NAME, receivers: { TYPE: INSTANCE, … }, bound: N, on_full:
    /// POLICY)`, up to the `)`. The positional ones are expressions; the
    /// named ones, which only this call takes, ride in one trailing
    /// struct literal named [`SERVE_OPTIONS`] (`receivers:` in one named
    /// [`SERVE_RECEIVERS`], one init per type as written), so the call
    /// stays an ordinary call every walker reads ([`ServeSite::of`] reads
    /// it back). R1 names a serve site; R2 checks and lowers it.
    fn parse_serve_args(&mut self) -> Result<Vec<Expr>, Diag> {
        let mut args = Vec::new();
        let mut options: Vec<StructInit> = Vec::new();
        let mut opts_span: Option<Span> = None;
        while !self.at(&TokenKind::RParen) {
            let named = matches!(self.peek(), TokenKind::Ident(_)) && matches!(self.peek_at(1), TokenKind::Colon);
            if named {
                let key = self.expect_ident("argument name")?;
                if !matches!(key.name.as_str(), "as" | "receivers" | "bound" | "on_full") {
                    return Err(Diag::parse(
                        key.span,
                        format!(
                            "`api::serve` takes `as:`, `receivers:`, `bound:` and `on_full:`, got `{}:`",
                            key.name
                        ),
                    ));
                }
                if options.iter().any(|o| o.name.name == key.name) {
                    return Err(Diag::parse(key.span, format!("`{}:` is written twice", key.name)));
                }
                self.expect(TokenKind::Colon, ":")?;
                let value = if key.name == "receivers" {
                    let open = self.expect(TokenKind::LBrace, "{")?;
                    let mut inits = Vec::new();
                    while !self.at(&TokenKind::RBrace) {
                        let ty = self.expect_joined_path("the receiver's locus type")?;
                        self.expect(TokenKind::Colon, ":")?;
                        let v = self.parse_expr()?;
                        let span = ty.span.merge(v.span());
                        inits.push(StructInit { name: ty, value: v, span });
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    let close = self.expect(TokenKind::RBrace, "}")?;
                    let span = open.span.merge(close.span);
                    Expr::Struct {
                        path: QualifiedName { segments: vec![Ident::new(SERVE_RECEIVERS, span)], span },
                        inits,
                        span,
                        id: NodeId::NONE,
                    }
                } else {
                    self.parse_expr()?
                };
                let span = key.span.merge(value.span());
                opts_span = Some(opts_span.map_or(span, |s| s.merge(span)));
                options.push(StructInit { name: key, value, span });
            } else {
                if !options.is_empty() {
                    return Err(Diag::parse(
                        self.peek_token().span,
                        "`api::serve`'s named arguments follow its surface and its transport",
                    ));
                }
                args.push(self.parse_expr()?);
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        if let Some(span) = opts_span {
            args.push(Expr::Struct {
                path: QualifiedName { segments: vec![Ident::new(SERVE_OPTIONS, span)], span },
                inits: options,
                span,
                id: NodeId::NONE,
            });
        }
        Ok(args)
    }

    fn parse_postfix(&mut self) -> Result<Expr, Diag> {
        let mut expr = self.parse_primary()?;
        loop {
            match self.peek() {
                TokenKind::Dot => {
                    self.bump();
                    // Allow numeric tuple-field access: `t.0`,
                    // `t.1`, etc. The token shows up as IntLit;
                    // we treat it as an Ident with the digit
                    // string as the name, so codegen / typecheck
                    // can detect tuple-shaped field access by
                    // checking `name.parse::<usize>()`.
                    let name = if let TokenKind::IntLit(n) = self.peek().clone() {
                        let span = self.peek_token().span;
                        self.bump();
                        Ident::new(n.to_string(), span)
                    } else {
                        self.expect_member_name("field or method name")?
                    };
                    let span = expr.span().merge(name.span);
                    // Chain terminal `each { ... }` (2026-08-04):
                    // the ONLY place a block argument exists. Safe
                    // to claim unconditionally after `.each` — no
                    // type is named `each`, so `{` here can never
                    // open a struct literal, and a user method
                    // cannot take a block. The block becomes the
                    // call's sole argument; the chain desugar
                    // splices it as the fused loop's body with `it`
                    // bound (no closure semantics — see chains.rs).
                    if name.name == "each"
                        && matches!(self.peek(), TokenKind::LBrace)
                    {
                        let b = self.parse_block()?;
                        let bspan = b.span;
                        let span2 = span.merge(bspan);
                        expr = Expr::Call {
                            id: crate::ast::NodeId::NONE,
                            callee: Box::new(Expr::Field {
                                receiver: Box::new(expr),
                                name,
                                span,
                            }),
                            args: vec![Expr::Block(b)],
                            span: span2,
                        };
                        continue;
                    }
                    expr = Expr::Field {
                        receiver: Box::new(expr),
                        name,
                        span,
                    };
                }
                TokenKind::ColonColon => {
                    self.bump();
                    let name = self.expect_member_name("name after `::`")?;
                    let span = expr.span().merge(name.span);
                    expr = Expr::Path2 {
                        receiver: Box::new(expr),
                        name,
                        span,
                    };
                }
                TokenKind::LParen => {
                    let lp = self.bump();
                    let serve = matches!(&expr, Expr::Path(qn)
                        if qn.segments.len() == 2 && qn.segments[0].name == "api" && qn.segments[1].name == "serve");
                    let mut args = Vec::new();
                    if serve {
                        args = self.parse_serve_args()?;
                    } else if !self.at(&TokenKind::RParen) {
                        args.push(self.parse_expr()?);
                        // A trailing comma before `)` is accepted, as
                        // in a struct literal (friction sweep
                        // 2026-10-12): `f(a, b,)`.
                        while self.eat(&TokenKind::Comma) {
                            if self.at(&TokenKind::RParen) {
                                break;
                            }
                            args.push(self.parse_expr()?);
                        }
                    }
                    let rp = self.expect(TokenKind::RParen, ")")?;
                    let span = expr.span().merge(rp.span);
                    expr = Expr::Call {
                        id: crate::ast::NodeId::NONE,
                        callee: Box::new(expr),
                        args,
                        span,
                    };
                    let _ = lp;
                }
                TokenKind::LBracket => {
                    let lb = self.bump();
                    let index = self.parse_index_expr()?;
                    // GH #1948: `bounded[String; 4] { }` in value position
                    // reads as an index of a name `bounded` and stopped at
                    // the `;` with "expected ]". Say what it is instead.
                    if self.at(&TokenKind::Semi)
                        && matches!(&expr, Expr::Ident(id) if id.name == "bounded")
                    {
                        return Err(Diag::parse(
                            expr.span().merge(self.peek_token().span),
                            "`bounded[T; N]` is a type, not a value: write the \
                             list as an array literal where its type is declared, \
                             `let mut xs: bounded[String; 4] = [];` (or `= [\"a\", \"b\"]`), \
                             and add to it with `xs.push(x) or …` \
                             (spec/types.md § bounded[T; N])",
                        ));
                    }
                    let rb = self.expect(TokenKind::RBracket, "]")?;
                    let span = expr.span().merge(rb.span);
                    expr = Expr::Index {
                        receiver: Box::new(expr),
                        index: Box::new(index),
                        span,
                    };
                    let _ = lb;
                }
                _ => break,
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr, Diag> {
        let span = self.peek_token().span;
        match self.peek().clone() {
            TokenKind::IntLit(n) => {
                self.bump();
                Ok(Expr::Literal(Literal::Int(n), span))
            }
            TokenKind::U64Lit(n) => {
                self.bump();
                Ok(Expr::Literal(Literal::U64(n), span))
            }
            TokenKind::FloatLit(f) => {
                self.bump();
                Ok(Expr::Literal(Literal::Float(f), span))
            }
            TokenKind::DecimalLit(s) => {
                self.bump();
                Ok(Expr::Literal(Literal::Decimal(s), span))
            }
            TokenKind::StringLit(s) => {
                self.bump();
                Ok(Expr::Literal(Literal::String(s), span))
            }
            TokenKind::FStringLit(parts) => {
                self.bump();
                self.lower_fstring_parts(parts, span)
            }
            TokenKind::True => {
                self.bump();
                Ok(Expr::Literal(Literal::Bool(true), span))
            }
            TokenKind::False => {
                self.bump();
                Ok(Expr::Literal(Literal::Bool(false), span))
            }
            TokenKind::Nil => {
                self.bump();
                Ok(Expr::Literal(Literal::Nil, span))
            }
            TokenKind::QuantityLit(value, unit) => {
                self.bump();
                Ok(Expr::Literal(Literal::Quantity { value, unit }, span))
            }
            TokenKind::TimeLit(s) => {
                self.bump();
                Ok(Expr::Literal(Literal::Time(s), span))
            }
            TokenKind::BytesLit(b) => {
                self.bump();
                Ok(Expr::Literal(Literal::Bytes(b), span))
            }
            TokenKind::KwSelf => {
                self.bump();
                Ok(Expr::KwSelf(span))
            }
            TokenKind::LParen => {
                self.bump();
                let mut elems = Vec::new();
                elems.push(self.parse_expr()?);
                let mut is_tuple = false;
                while self.eat(&TokenKind::Comma) {
                    is_tuple = true;
                    if self.at(&TokenKind::RParen) {
                        break;
                    }
                    elems.push(self.parse_expr()?);
                }
                let close = self.expect(TokenKind::RParen, ")")?;
                if is_tuple {
                    Ok(Expr::Tuple(elems, span.merge(close.span)))
                } else {
                    Ok(elems.into_iter().next().unwrap())
                }
            }
            TokenKind::LBracket => {
                self.bump();
                let mut elems = Vec::new();
                if !self.at(&TokenKind::RBracket) {
                    let first = self.parse_expr()?;
                    // `[val; N]` repetition form. The semicolon
                    // disambiguates from the comma-list shape.
                    // N must be a const Int literal at v0 — no
                    // const-eval engine yet; that's a follow-up
                    // when a workload needs computed sizes.
                    if self.eat(&TokenKind::Semi) {
                        let count_expr = self.parse_expr()?;
                        let count = match &count_expr {
                            Expr::Literal(Literal::Int(n), _) if *n >= 0 => {
                                *n as u64
                            }
                            _ => {
                                return Err(Diag::parse(
                                    count_expr.span(),
                                    "array-repeat count must be a non-negative integer literal at v0",
                                ));
                            }
                        };
                        let close = self.expect(TokenKind::RBracket, "]")?;
                        return Ok(Expr::ArrayRepeat {
                            val: Box::new(first),
                            count,
                            span: span.merge(close.span),
                        });
                    }
                    elems.push(first);
                    while self.eat(&TokenKind::Comma) {
                        // Allow a trailing comma — the multi-line
                        // form is idiomatic. Mirrors the same
                        // shape adapter/struct_init blocks already
                        // accept.
                        if self.at(&TokenKind::RBracket) {
                            break;
                        }
                        elems.push(self.parse_expr()?);
                    }
                }
                let close = self.expect(TokenKind::RBracket, "]")?;
                Ok(Expr::Array(elems, span.merge(close.span)))
            }
            TokenKind::LBrace => {
                let block = self.parse_block()?;
                Ok(Expr::Block(block))
            }
            TokenKind::If => Ok(self.parse_if_chain()?.realize(true).into_expr()),
            TokenKind::Match => {
                let m = self.parse_match_stmt()?;
                Ok(Expr::Match(Box::new(m)))
            }
            // (Previously this dispatch had a fallthrough for
            // primitive-type keywords and bus keywords used as
            // expression-position identifiers. After the
            // capitalize-types + bus-send-operator refactor,
            // primitive types are predefined identifiers and
            // `publish`/`subscribe` are no longer used as
            // expression-position names.)

            // Identifier — might be ident, path, struct expression, or call.
            TokenKind::Ident(name) => {
                // Look-ahead for "sum(" or "prod(" to recognize as builtins.
                //
                // GH #863: unless THIS parse already reported a free
                // `fn sum` / `fn prod`. The declaration is the one
                // mistake; claiming its call sites afterwards would
                // add `expected ), got Comma` on top of the sentence
                // that already says what to rename. Fall through to
                // the ordinary call path instead (the program does
                // not compile either way — `parse` fails whenever
                // `diags` is non-empty).
                let claimed = (name == "sum" || name == "prod")
                    && !self.builtin_named_as_fn.contains(&name.as_str());
                if claimed && matches!(self.peek_at(1), TokenKind::LParen) {
                    let is_sum = name == "sum";
                    let word = if is_sum { "sum" } else { "prod" };
                    self.bump();
                    self.expect(TokenKind::LParen, "(")?;
                    let inner = self.parse_expr()?;
                    // GH #863: a comma here means the author wrote a
                    // CALL — `sum(a, b)` — to a fn they believe they
                    // declared. `expected ), got Comma` named the
                    // token and nothing else; say which form claimed
                    // the name and that it takes one argument.
                    if self.at(&TokenKind::Comma) {
                        return Err(Diag::parse(
                            self.peek_token().span,
                            format!(
                                "`{}(...)` is a built-in aggregate over \
                                 ONE argument, not a call with several; \
                                 `{}` also cannot name a fn (see \
                                 spec/tokens.md § Built-in identifiers)",
                                word, word
                            ),
                        ));
                    }
                    let close = self.expect(TokenKind::RParen, ")")?;
                    let sp = span.merge(close.span);
                    return Ok(if is_sum {
                        Expr::Sum(Box::new(inner), sp)
                    } else {
                        Expr::Prod(Box::new(inner), sp)
                    });
                }
                let mut qn = self.parse_qualified_name()?;
                // GH #1934: `U256::f` and `I256::f` name the functions of
                // `std::u256` and `std::i256` (`U256::from_int(n)`,
                // `U256::parse(s)`): the type's own name is the spelling,
                // the namespace the table the checker and lowering read.
                if qn.segments.len() == 2 {
                    if let Some(ns) = wide_namespace(&qn.segments[0].name) {
                        let at = qn.segments[0].span;
                        qn.segments[0] = Ident::new(ns.to_string(), at);
                        qn.segments.insert(0, Ident::new("std".to_string(), at));
                    }
                }
                // Struct literal: NAME { fields }
                // We must distinguish from block expressions; treat
                // `IDENT {` followed by struct-init shape as struct.
                if self.at(&TokenKind::LBrace) && self.looks_like_struct_lit() {
                    return self.parse_struct_literal(qn);
                }
                if qn.segments.len() == 1 {
                    Ok(Expr::Ident(qn.segments.into_iter().next().unwrap()))
                } else {
                    Ok(Expr::Path(qn))
                }
            }
            other => {
                // GH #725: a reserved word this parse ALREADY
                // reported as a name is read back here — the body of
                // the declaration that named it (`return tier + 1;`,
                // `println("{}", where)`). The mistake has been
                // stated once, at the declaration; re-stating it at
                // every use is the cascade the author had to dig
                // through. Take it as the identifier it was meant to
                // be and keep parsing. Never for a word that has not
                // been reported: a keyword in expression position
                // with no misnamed declaration behind it is a
                // different mistake and keeps its own message.
                if let Some(kw) = other.keyword_lexeme() {
                    if self.reserved_as_name.contains(&kw) {
                        self.bump();
                        return Ok(Expr::Ident(Ident::new(kw, span)));
                    }
                }
                Err(Diag::parse(
                    span,
                    format!("expected expression, got {:?}", other),
                ))
            }
        }
    }

    fn looks_like_struct_lit(&self) -> bool {
        // We've just parsed an ident path and see `{`. This could be
        // a struct literal or a block. We use a simple heuristic:
        // a `{` here in expression position is a struct literal if
        // either the brace is followed by `}` (empty struct) or the
        // next non-trivial token is IDENT and then `:`.
        if !matches!(self.peek(), TokenKind::LBrace) {
            return false;
        }
        // Peek inside the brace. The field-name position accepts the
        // same framework keywords `parse_struct_init` does — the two
        // disagreed, so `Row { tier: 1 }` failed the lookahead, fell
        // through to "expression followed by a block", and reported
        // `expected ;, got LBrace` pointing at `Row {` without ever
        // mentioning `tier`. The field was declarable, readable and
        // assignable; only naming it in a literal was blocked, which
        // is the strangest possible surface for the restriction.
        match self.peek_at(1) {
            TokenKind::RBrace => true,
            TokenKind::Ident(_) => matches!(self.peek_at(2), TokenKind::Colon),
            other => {
                // GH #725: and a reserved word this parse already
                // reported as a name — the type it belongs to was
                // declared with that field, so the literal that
                // fills it must still read as a literal. Otherwise
                // one bad field declaration resurrects exactly the
                // `expected ;, got LBrace` misdirection above at
                // every construction site.
                let recovered = other
                    .keyword_lexeme()
                    .is_some_and(|kw| self.reserved_as_name.contains(&kw));
                (try_member_keyword_as_name(other).is_some() || recovered)
                    && matches!(self.peek_at(2), TokenKind::Colon)
            }
        }
    }

    fn parse_struct_literal(&mut self, qn: QualifiedName) -> Result<Expr, Diag> {
        let lb = self.expect(TokenKind::LBrace, "{")?;
        let mut inits = Vec::new();
        if !self.at(&TokenKind::RBrace) {
            inits.push(self.parse_struct_init()?);
            while self.eat(&TokenKind::Comma) {
                if self.at(&TokenKind::RBrace) {
                    break;
                }
                inits.push(self.parse_struct_init()?);
            }
        }
        let close = self.expect(TokenKind::RBrace, "}")?;
        let _ = lb;
        Ok(Expr::Struct {
            id: crate::ast::NodeId::NONE,
            span: qn.span.merge(close.span),
            path: qn,
            inits,
        })
    }

    fn parse_struct_init(&mut self) -> Result<StructInit, Diag> {
        // v1.x-8: parity with parse_struct_field — admit
        // framework keywords as field names in struct literals
        // so `Cmd { run: my_fn }` parses.
        let name = self.expect_member_name("field name")?;
        self.expect(TokenKind::Colon, ":")?;
        let value = self.parse_expr()?;
        let span = name.span.merge(value.span());
        Ok(StructInit { name, value, span })
    }

    fn peek_binop(&self) -> Option<BinOp> {
        Some(match self.peek() {
            TokenKind::Plus => BinOp::Add,
            TokenKind::Minus => BinOp::Sub,
            TokenKind::Star => BinOp::Mul,
            TokenKind::Slash => BinOp::Div,
            TokenKind::Percent => BinOp::Mod,
            TokenKind::EqEq => BinOp::Eq,
            TokenKind::NotEq => BinOp::NotEq,
            TokenKind::Lt => BinOp::Lt,
            TokenKind::Gt => BinOp::Gt,
            TokenKind::LtEq => BinOp::LtEq,
            TokenKind::GtEq => BinOp::GtEq,
            TokenKind::AndAnd => BinOp::And,
            TokenKind::OrOr => BinOp::Or,
            TokenKind::Amp => BinOp::BitAnd,
            TokenKind::Pipe => BinOp::BitOr,
            TokenKind::Caret => BinOp::BitXor,
            TokenKind::Shl => BinOp::Shl,
            TokenKind::Shr => BinOp::Shr,
            _ => return None,
        })
    }

    /// v1.x-10: lower a pre-split f-string into a chain of
    /// `Lit + to_string(expr) + Lit + ...` concatenations.
    ///
    /// Spans inside an interpolation are shifted into the enclosing
    /// file by [`shift_span`] before parsing, so a type error on
    /// `f"{point}"` underlines `point`.
    ///
    /// Each `Interp(body)` substring is re-lexed + re-parsed as an
    /// Hale expression via a fresh inner parser. That lets `f"{a + b * 2}"`
    /// and `f"{user.name}"` work without growing this routine.
    /// Empty bodies are rejected at the lexer; an Interp here is
    /// always non-empty.
    fn lower_fstring_parts(
        &mut self,
        parts: Vec<FStringPart>,
        span: Span,
    ) -> Result<Expr, Diag> {
        let mut pieces: Vec<Expr> = Vec::new();
        for part in parts {
            match part {
                FStringPart::Lit(s) => {
                    if !s.is_empty() {
                        pieces.push(Expr::Literal(Literal::String(s), span));
                    }
                }
                FStringPart::Interp { body, start, end } => {
                    // GH #469 A4: the sub-parse works on a private
                    // string, so its spans are offsets into THAT
                    // string — 0-based, i.e. the top of the file.
                    // Shifting the token spans before parsing fixes
                    // every span downstream at once (AST nodes, the
                    // typechecker's errors, the formatter) instead of
                    // just the parse errors raised right here.
                    let isp = Span::new(start, end.max(start));
                    // GH #469 A3: `{expr:spec}`. The spec is
                    // validated HERE, at parse time, so a typo in a
                    // format spec is a parse error with a caret on
                    // the interpolation rather than something the
                    // backend discovers later.
                    let (expr_src, spec_text) =
                        crate::fstring::split_spec(&body);
                    if let Some(sp) = spec_text {
                        crate::fstring::FormatSpec::parse(sp).map_err(
                            |m| {
                                Diag::parse(
                                    isp,
                                    format!(
                                        "f-string interpolation \
                                         `{{{}}}`: {}",
                                        body, m
                                    ),
                                )
                            },
                        )?;
                    }
                    let spec_text = spec_text.map(|s| s.to_string());
                    let body = expr_src.to_string();
                    let mut tokens =
                        crate::lexer::lex(&body).map_err(|diags| {
                            let msg = diags
                                .iter()
                                .map(|d| d.message.clone())
                                .collect::<Vec<_>>()
                                .join("; ");
                            Diag::parse(
                                isp,
                                format!(
                                    "f-string interpolation `{{{}}}`: {}",
                                    body, msg
                                ),
                            )
                        })?;
                    for t in &mut tokens {
                        t.span = shift_span(t.span, start, end);
                    }
                    let mut sub = Parser::new(tokens);
                    // GH #725: the sub-parser recovers from a
                    // reserved word used as a name by RECORDING a
                    // diagnostic and returning a placeholder, so its
                    // `diags` are load-bearing — dropping them would
                    // let `f"{x.restart}"` parse silently. Carry the
                    // already-reported set in (so a word named once
                    // in the enclosing file isn't re-reported inside
                    // an interpolation) and carry both back out.
                    sub.reserved_as_name =
                        std::mem::take(&mut self.reserved_as_name);
                    // GH #863: the same handoff for the built-in
                    // call forms already reported as a fn name, so
                    // `f"{sum(a, b)}"` after a reported `fn sum`
                    // parses as the ordinary call it was written as.
                    sub.builtin_named_as_fn =
                        std::mem::take(&mut self.builtin_named_as_fn);
                    let parsed = sub.parse_expr();
                    self.reserved_as_name =
                        std::mem::take(&mut sub.reserved_as_name);
                    self.builtin_named_as_fn =
                        std::mem::take(&mut sub.builtin_named_as_fn);
                    self.diags.append(&mut sub.diags);
                    let expr = parsed.map_err(|d| {
                        Diag::parse(
                            // The inner diag's span is already
                            // shifted; keep it, so the caret lands on
                            // the offending token rather than on the
                            // whole interpolation.
                            d.span,
                            format!(
                                "f-string interpolation `{{{}}}`: {}",
                                body, d.message
                            ),
                        )
                    })?;
                    // Reject trailing tokens — interpolation must be one expr.
                    if !sub.at_eof() {
                        return Err(Diag::parse(
                            isp,
                            format!(
                                "f-string interpolation `{{{}}}`: unexpected trailing tokens",
                                body
                            ),
                        ));
                    }
                    // Wrap in `to_string(expr)` so any printable
                    // type renders the same way println would render
                    // it — or in `__fmt(expr, "spec")` when the
                    // author asked for a specific rendering. `__fmt`
                    // subsumes `to_string`: it needs the value, not
                    // its text, because `{n:x}` and `{r:.2}` are
                    // decisions about how to turn the value INTO
                    // text and are unrecoverable afterwards.
                    let call = match &spec_text {
                        Some(sp) => Expr::Call {
                            id: crate::ast::NodeId::NONE,
                            callee: Box::new(Expr::Ident(Ident::new(FMT_BUILTIN, isp))),
                            args: vec![
                                expr,
                                Expr::Literal(
                                    Literal::String(sp.clone()),
                                    isp,
                                ),
                            ],
                            span: isp,
                        },
                        None => Expr::Call {
                            id: crate::ast::NodeId::NONE,
                            callee: Box::new(Expr::Ident(Ident::new("to_string", isp))),
                            args: vec![expr],
                            span: isp,
                        },
                    };
                    pieces.push(call);
                }
            }
        }

        // Ensure there is at least one String piece so the type of
        // the whole expression is String — `f""` → "", `f"{x}"` →
        // "" + to_string(x).
        if pieces.is_empty()
            || !matches!(&pieces[0], Expr::Literal(Literal::String(_), _))
        {
            pieces.insert(
                0,
                Expr::Literal(Literal::String(String::new()), span),
            );
        }

        // Fold via left-associative `+`.
        let mut iter = pieces.into_iter();
        let mut acc = iter.next().unwrap();
        for next in iter {
            acc = Expr::Binary {
                op: BinOp::Add,
                left: Box::new(acc),
                right: Box::new(next),
                span,
            };
        }
        Ok(acc)
    }

    fn at_eof(&self) -> bool {
        matches!(self.peek(), TokenKind::Eof)
    }
}

/// GH #1995 E3: one link of an `if` chain as parsed: a plain `if` or an
/// `if let`, its then-block, and what follows its `else`.
struct IfLink {
    head: IfHead,
    then_block: Block,
    else_branch: Option<IfElse>,
    span: Span,
}

enum IfHead {
    Cond(Expr),
    /// `if let PATTERN = SCRUTINEE`
    Let { pattern: Pattern, scrutinee: Expr },
}

enum IfElse {
    Block(Block),
    Link(Box<IfLink>),
}

/// A realized link: the `if` it always was, or the match an `if let` is.
enum IfRealized {
    If(IfStmt),
    Match(MatchStmt),
}

impl IfRealized {
    fn into_stmt(self) -> Stmt {
        match self {
            IfRealized::If(i) => Stmt::If(i),
            IfRealized::Match(m) => Stmt::Match(m),
        }
    }

    fn into_expr(self) -> Expr {
        match self {
            IfRealized::If(i) => Expr::If(Box::new(i)),
            IfRealized::Match(m) => Expr::Match(Box::new(m)),
        }
    }

    fn span(&self) -> Span {
        match self {
            IfRealized::If(i) => i.span,
            IfRealized::Match(m) => m.span,
        }
    }

    /// The block an `else` holds when what follows it is not an `if`
    /// the `IfStmt` can chain: the link as the block's value, or as its
    /// one statement.
    fn into_block(self, value: bool) -> Block {
        let span = self.span();
        if value {
            Block { stmts: Vec::new(), tail: Some(Box::new(self.into_expr())), span }
        } else {
            Block { stmts: vec![self.into_stmt()], tail: None, span }
        }
    }
}

impl IfLink {
    /// WS3.2: is this chain value-producing — does every reachable arm
    /// end in a tail expression? Only such an `if` may become a block's
    /// tail; a side-effect `if` (any arm tail-less, or no `else`) stays a
    /// statement so codegen never lowers a tail-less arm as a value. An
    /// `if let` link is held to the same rule.
    fn value_producing(&self) -> bool {
        if self.then_block.tail.is_none() {
            return false;
        }
        match &self.else_branch {
            Some(IfElse::Block(blk)) => blk.tail.is_some(),
            Some(IfElse::Link(nested)) => nested.value_producing(),
            None => false,
        }
    }

    /// The statement (`value == false`) or the value this chain is. A
    /// plain link is an `IfStmt`; an `if let` link is the two-arm match
    /// it means, `match e { P -> { A }, _ -> { B } }` (`{ }` with no
    /// `else`), whose arms are blocks as a statement and block values
    /// as a value, so the check types each arm as an `if`'s arms are
    /// typed. A link after `else` that the `IfStmt` cannot chain (an
    /// `if let`, or anything after one) is the `else` block's statement
    /// or value.
    fn realize(self, value: bool) -> IfRealized {
        let IfLink { head, then_block, else_branch, span } = self;
        match head {
            IfHead::Cond(cond) => {
                let else_block = else_branch.map(|e| {
                    Box::new(match e {
                        IfElse::Block(b) => ElseBranch::Else(b),
                        IfElse::Link(link) => match link.realize(value) {
                            IfRealized::If(i) => ElseBranch::ElseIf(i),
                            other => ElseBranch::Else(other.into_block(value)),
                        },
                    })
                });
                IfRealized::If(IfStmt { cond, then_block, else_block, span })
            }
            IfHead::Let { pattern, scrutinee } => {
                let form = if else_branch.is_some() { MatchForm::IfLetElse } else { MatchForm::IfLet };
                let else_block = match else_branch {
                    Some(IfElse::Block(b)) => b,
                    Some(IfElse::Link(link)) => link.realize(value).into_block(value),
                    // no `else`: an empty block where the `else` would be
                    None => Block {
                        stmts: Vec::new(),
                        tail: None,
                        span: Span::new(then_block.span.end.as_usize(), then_block.span.end.as_usize()),
                    },
                };
                let arm = |pattern: Pattern, body: Block| {
                    let span = body.span;
                    let body = if value { MatchArmBody::Expr(Expr::Block(body)) } else { MatchArmBody::Block(body) };
                    MatchArm { pattern, guard: None, body, span }
                };
                let wildcard = Pattern::Wildcard(else_block.span);
                IfRealized::Match(MatchStmt {
                    scrutinee,
                    arms: vec![arm(pattern, then_block), arm(wildcard, else_block)],
                    span,
                    form,
                })
            }
        }
    }
}

/// GH #1995 E3: a name as the binding pattern it is in a `let … else`.
fn name_pattern(name: Ident) -> Pattern {
    if name.name == "_" {
        Pattern::Wildcard(name.span)
    } else {
        Pattern::Binding(name)
    }
}

/// The names a pattern binds, in the order written, each once. An
/// or-pattern's alternatives bind the same names (the checker's rule), so
/// its first alternative's are its names.
fn pattern_binders(p: &Pattern) -> Vec<Ident> {
    fn walk(p: &Pattern, out: &mut Vec<Ident>) {
        match p {
            Pattern::Binding(id) => {
                if !out.iter().any(|o| o.name == id.name) {
                    out.push(id.clone());
                }
            }
            Pattern::Constructor { args, .. } | Pattern::DotVariant { args, .. } | Pattern::Tuple(args, _) => {
                args.iter().for_each(|a| walk(a, out))
            }
            Pattern::Or(alts, _) => {
                if let Some(first) = alts.first() {
                    walk(first, out);
                }
            }
            Pattern::Literal(..) | Pattern::Wildcard(_) => {}
        }
    }
    let mut out = Vec::new();
    walk(p, &mut out);
    out
}

/// Convert an expression we just parsed (in a stmt position) to an
/// LValue if possible; else error.
///
/// `self.x = ...` is supported by treating `self` as the LValue head
/// (synthetic Ident with the name "self"). The downstream type
/// checker is responsible for resolving the synthetic head against
/// the enclosing locus's params.
fn expr_to_lvalue(expr: Expr, op_span: Span) -> Result<LValue, Diag> {
    match expr {
        Expr::Ident(i) => Ok(LValue {
            span: i.span,
            head: i,
            tail: Vec::new(),
        }),
        Expr::KwSelf(span) => {
            // A bare `self = ...` is rejected; `self` must be
            // followed by at least one field access. We surface this
            // when no tail is built up.
            Err(Diag::parse(
                op_span,
                "cannot assign to `self` directly; use `self.field = ...`",
            ))
            .map_err(|d| {
                let _ = span;
                d
            })
        }
        Expr::Field { receiver, name, .. } => {
            // Accept `self.field = ...` by synthesizing a
            // self-headed LValue.
            let mut lv = match *receiver {
                Expr::KwSelf(s) => LValue {
                    head: Ident::new("self", s),
                    tail: Vec::new(),
                    span: s,
                },
                other => expr_to_lvalue(other, op_span)?,
            };
            let span = lv.span.merge(name.span);
            lv.tail.push(LValueSeg::Field(name));
            lv.span = span;
            Ok(lv)
        }
        Expr::Index { receiver, index, span } => {
            let mut lv = match *receiver {
                Expr::KwSelf(s) => LValue {
                    head: Ident::new("self", s),
                    tail: Vec::new(),
                    span: s,
                },
                other => expr_to_lvalue(other, op_span)?,
            };
            lv.tail.push(LValueSeg::Index(*index));
            lv.span = lv.span.merge(span);
            Ok(lv)
        }
        other => Err(Diag::parse(
            other.span(),
            "expression is not assignable",
        )),
    }
}

/// Pratt binding powers for binary operators. Higher = tighter
/// binding. Returns (left, right) bp. For non-associative ops we
/// return (n, n+1) to disallow chaining at the same level.
fn bin_op_bp(op: BinOp) -> (u8, u8) {
    use BinOp::*;
    match op {
        Or => (3, 4),
        And => (5, 6),
        Eq | NotEq => (7, 7),       // non-assoc
        Lt | Gt | LtEq | GtEq => (9, 9), // non-assoc
        BitOr => (11, 12),
        BitXor => (13, 14),
        BitAnd => (15, 16),
        Shl | Shr => (17, 18),
        Add | Sub => (19, 20),
        Mul | Div | Mod => (21, 22),
    }
}

/// GH #725: the sentence for a reserved word written where a name
/// belongs. `what` is the declaration context the parser was in
/// ("params field name", "variable name", ...), so the message says
/// both which word is reserved and what the author was declaring.
/// `spec/tokens.md` § Reserved words is the canonical
/// list; Hale has no escaped-identifier form, so renaming is the
/// only fix and the message says so instead of leaving the author
/// hunting for an escape.
fn reserved_name_message(kw: &str, what: &str) -> String {
    // The call sites spell the context as "<thing> name" so the
    // non-keyword fallback can read "expected param name, got ...".
    // Here the sentence already says "name", so drop the suffix.
    let thing = what.strip_suffix(" name").unwrap_or(what);
    let article = match thing.as_bytes().first() {
        Some(b'a') | Some(b'e') | Some(b'i') | Some(b'o') | Some(b'u') => "an",
        _ => "a",
    };
    format!(
        "`{}` is a reserved word and cannot name {} {}; rename it (Hale \
         has no escaped-identifier form — spec/tokens.md lists every \
         reserved word)",
        kw, article, thing
    )
}

/// Why the four printers are claimed — shared, because the reason is
/// the same sentence for all of them and it is not the usual one.
/// GH #1417 (R4): the refusal of `@gated(role: R)`, which gated a handler,
/// an `expose` or a `publish` through the api binding.
const RETIRED_GATED: &str = "`@gated` is retired: a role requirement is `requires` on the \
     operation's row, `api NAME { rpc Locus::handler requires: [role]; }` or \
     `@rpc(requires: [role])` on the handler, and on a stream the topic binding's \
     `Topic: self.hub requires: [role];` (spec/api.md)";

/// F.57: the refusal of the removed `module NAME { … }` declaration.
const REMOVED_MODULE_DECL: &str = "`module` declarations were removed: a module is a directory, \
     reached by `import \"path\" as name;`. Move the declarations inside `module NAME { }` to the \
     top level, or into their own file or directory and import it (spec/decisions.md F.57)";

/// GH #1417 (R4): the refusal of `bindings { api: … }`, with its `roles:`,
/// `serve:`, `http(…)` and the exposed reads it made of `expose` members.
const RETIRED_API_BINDING: &str = "`bindings { api: … }` is retired: a program serves a surface. \
     Declare the operations as `api NAME { rpc Locus::handler requires: [role]; }` \
     (or `@rpc` on the handler) and serve them from an exposure param, `web: api::Exposure = \
     api::serve(NAME, unix::Rpc { … }, …);` or over `http::Rpc { … }`, the role sources being the transport's `roles:` and \
     `principals:`; a stream is a topic binding to a hub, `Topic: self.hub requires: \
     [role];`; a read is an `rpc` row whose handler returns the value (spec/api.md)";

const PRINTER_CLAIM: &str =
    "the printers are variadic over every printable type, and the \
     Hale-source standard library is merged into this same global fn \
     namespace — the declaration would capture the LIBRARY's own \
     `print(...)` calls";

/// GH #863 / GH #880: the built-in call forms a free `fn` may not be
/// named after — every name the compiler answers at a BARE call site,
/// where a user declaration of that name is unreachable (or, for the
/// printers, reachable from code that never asked for it).
///
/// The second field is the clause the diagnostic splices in to say
/// *why* the call site answers the name; `None` selects the common
/// "every `NAME(...)` call site lowers to the builtin".
///
/// Names deliberately NOT listed, each probed at one and two
/// arguments through `hale check`, `hale build` and a RUN of the
/// built binary (GH #880):
///
/// - The rest of the element-chain vocabulary (`map`, `filter`,
///   `any`, `all`, `first`, `find`, `each`, `take`, `skip`,
///   `enumerate`, `count`, `into`, `sort_into`, `reverse_into`,
///   `group_count_into`) is recognized only AFTER a `.`, so a free
///   fn of that name is called as written —
///   `crates/hale-codegen/tests/fixtures/lib-enum-iface/lib.hl`
///   really does declare `fn first()`.
/// - The `bounded[T; N]` intrinsics (`count`, `clear`, `truncate`,
///   `push`, `at`, `set`) and the accumulator vocabulary (`count`,
///   `mean`) are claimed only when the argument IS a bounded
///   receiver, or inside a closure assertion. Outside that the user
///   fn wins, and `dna/tests/books_slice_test.hl` declares a free
///   `fn count(...)` that builds and runs its own body — claiming
///   the name would break a real program. GH #892 made the
///   bounded-receiver case yield too: a declaration whose first
///   parameter is the receiver's own `bounded[T; N]` shadows the
///   intrinsic in the checker and in codegen alike, so these six
///   names stay the program's to take at every argument type.
/// - `B`, `c`, `sigma`, `phi`, `k_max`, `span_max`, `length` and
///   `empty` are in spec/tokens.md's built-in identifier table but
///   no call site claims them; each builds and runs its own body.
/// - `bubble` and the other recovery words are refused as free fn
///   names by `reject_recovery_word_as_free_fn`.
const BUILTIN_CALL_FORMS: &[(&str, Option<&str>)] = &[
    // Claimed by THIS parser at expression head: `sum(` / `prod(`
    // produce `Expr::Sum` / `Expr::Prod`, never a call.
    ("sum", None),
    ("prod", None),
    // Claimed by codegen's `lower_expr` `Expr::Call` arms, each
    // matched on the callee name ahead of `user_fns`. `min`, `max`,
    // `abs`, `to_string`, `Int` and `Float` silently ran the BUILTIN
    // and never the body until GH #863 / GH #880.
    ("min", None),
    ("max", None),
    ("abs", None),
    ("to_string", None),
    (
        "Int",
        Some("`Int(x)` is the built-in Float → Int narrowing cast"),
    ),
    (
        "Float",
        Some("`Float(x)` is the built-in Int → Float widening cast"),
    ),
    (
        "len",
        Some(
            "`len(...)` is polymorphic over String, Bytes and \
             `bounded`, and is answered at the call site ahead of \
             every user fn",
        ),
    ),
    ("starts_with", None),
    ("contains", None),
    // Statement position. The four printers reach `user_fns` FIRST,
    // so the declaration is not hijacked — it hijacks, which is
    // worse: `fn print(a: Int)` retargeted the stdlib prelude's own
    // `print("...")` calls and the program died as ``fn `print` arg
    // 0 type mismatch: expected Int, got String``, pointing at
    // neither the declaration nor any call the author wrote.
    ("print", Some(PRINTER_CLAIM)),
    ("println", Some(PRINTER_CLAIM)),
    ("eprint", Some(PRINTER_CLAIM)),
    ("eprintln", Some(PRINTER_CLAIM)),
    (
        "check_closures",
        Some(
            "`check_closures()` is the explicit-epoch closure \
             surface and is answered at statement position ahead of \
             every user fn",
        ),
    ),
    (
        FMT_BUILTIN,
        Some(
            "`__fmt(...)` is what an f-string interpolation \
             desugars into",
        ),
    ),
];

/// The [`BUILTIN_CALL_FORMS`] entry `name` spells, if any.
pub fn builtin_call_form(
    name: &str,
) -> Option<(&'static str, Option<&'static str>)> {
    BUILTIN_CALL_FORMS.iter().copied().find(|(w, _)| *w == name)
}

/// The primitive type of a literal const initializer (`3`, `-1.5`,
/// `2.50d`, `"x"`, `true`, `b"x"`): the type `const X = …;` takes when
/// it states none.
fn literal_prim(e: &Expr) -> Option<PrimType> {
    match e {
        Expr::Literal(lit, _) => match lit {
            Literal::Int(_) => Some(PrimType::Int),
            Literal::U64(_) => Some(PrimType::U64),
            Literal::Float(_) => Some(PrimType::Float),
            // a literal const has no place to give it a scale: the default
            Literal::Decimal(_) => Some(PrimType::DECIMAL),
            Literal::String(_) => Some(PrimType::String),
            Literal::Bool(_) => Some(PrimType::Bool),
            Literal::Bytes(_) => Some(PrimType::Bytes),
            _ => None,
        },
        Expr::Unary { op: UnaryOp::Neg, operand, .. } => match literal_prim(operand)? {
            p @ (PrimType::Int | PrimType::Float | PrimType::Decimal(_)) => Some(p),
            _ => None,
        },
        _ => None,
    }
}

/// The lifecycle hook words: a locus member led by one of them is the
/// hook (`run() { … }`), and a locus METHOD may not take one of them as
/// its name — that name IS the hook. Contextual keywords (they lex as
/// `Ident`), so a field, parameter, local or free fn may be named by any.
const LIFECYCLE_WORDS: &[&str] =
    &["birth", "accept", "release", "run", "drain", "dissolve"];

fn is_lifecycle_word(s: &str) -> bool {
    LIFECYCLE_WORDS.contains(&s)
}

/// Hard keywords permitted in member-name position (post-`.`, a
/// `type` body's field, a struct literal's field). The post-dot
/// position is unambiguous, so it is safe to admit these declaration
/// words as field names: `err.closure` and `err.locus` on built-in
/// struct values, `x.type`, `d.in(s)`. Every lifecycle, closure,
/// recovery and locus-member word is a contextual keyword now and
/// arrives as an `Ident` anyway.
fn try_member_keyword_as_name(k: &TokenKind) -> Option<&'static str> {
    Some(match k {
        TokenKind::Locus => "locus",
        TokenKind::Type => "type",
        // GH #1076: `d.in(s)`, the conversion the unit dialect gives
        // meaning to, is an ordinary method call.
        TokenKind::In => "in",
        _ => return None,
    })
}

/// GH #1076: can `k` begin a type expression? What tells a scalar's
/// kind word (`type D = quantity Int in ns;`) from a type named by
/// that word (`type P = point;`).
fn starts_type_expr(k: &TokenKind) -> bool {
    matches!(
        k,
        TokenKind::Ident(_)
            | TokenKind::LBracket
            | TokenKind::LParen
            | TokenKind::Fn
    )
}

/// Canonical primitive type names. Recognized in type position;
/// unreserved elsewhere.
pub const PRIMITIVE_TYPE_NAMES: &[&str] = &[
    "Int", "U64", "I32", "U32", "I16", "U16", "I8", "U8", "Float", "Decimal", "U256", "I256", "String",
    "Bool", "Time", "Duration", "Bytes", "BytesView", "StringView", "BytesMut",
];

/// GH #1934: the `std` namespace a `U256::f` / `I256::f` path names
/// (and GH #2121's `U64::f`, `std::u64`; GH #2132's `I32::f` …
/// `U8::f`, `std::i32` … `std::u8`).
pub fn wide_namespace(type_name: &str) -> Option<&'static str> {
    match type_name {
        "U64" => Some("u64"),
        "I32" => Some("i32"),
        "U32" => Some("u32"),
        "I16" => Some("i16"),
        "U16" => Some("u16"),
        "I8" => Some("i8"),
        "U8" => Some("u8"),
        "U256" => Some("u256"),
        "I256" => Some("i256"),
        _ => None,
    }
}

/// The primitive a type position spelling `name` is (`Duration`,
/// `Int`), the parser's one table of them.
pub fn primitive_from_name(name: &str) -> Option<PrimType> {
    Some(match name {
        "Int" => PrimType::Int,
        "U64" => PrimType::U64,
        "I32" => PrimType::I32,
        "U32" => PrimType::U32,
        "I16" => PrimType::I16,
        "U16" => PrimType::U16,
        "I8" => PrimType::I8,
        "U8" => PrimType::U8,
        "Float" => PrimType::Float,
        "Decimal" => PrimType::DECIMAL,
        "U256" => PrimType::U256,
        "I256" => PrimType::I256,
        "String" => PrimType::String,
        "Bool" => PrimType::Bool,
        "Time" => PrimType::Time,
        "Duration" => PrimType::Duration,
        "Bytes" => PrimType::Bytes,
        "BytesView" => PrimType::BytesView,
        "BytesMut" => PrimType::BytesMut,
        "StringView" => PrimType::StringView,
        _ => return None,
    })
}

/// The desugaring target for `f"{x:spec}"` (GH #469 A3).
///
/// Not spellable in source — the leading underscores keep it out of
/// the identifier space an author would reach for, and nothing
/// resolves it except the checker and codegen arms that recognise
/// this exact name. It takes the VALUE plus the spec as a string
/// literal, rather than a pre-rendered string, because hex and
/// precision are choices about how to render and cannot be applied
/// after the fact.
pub const FMT_BUILTIN: &str = "__fmt";

/// Map a span produced by an f-string interpolation's sub-parse
/// (offsets into the isolated body string) onto the enclosing
/// source, where the body occupies `base..limit`.
///
/// Clamped to `limit` because escape processing shrinks the body:
/// `\"` is two source bytes and one body byte, so a naive `base + n`
/// can run past the closing `}` and, in a long interpolation, into
/// the next construct entirely. Clamping keeps the caret inside the
/// interpolation that actually produced the diagnostic, which is the
/// property that matters — a caret one column off is a nuisance, a
/// caret in an unrelated declaration is what A4 set out to fix.
fn shift_span(s: Span, base: usize, limit: usize) -> Span {
    let limit = limit.max(base);
    let lo = (base + s.start.as_usize()).min(limit);
    let hi = (base + s.end.as_usize()).clamp(lo, limit);
    Span::new(lo, hi)
}


/// GH #1951 item 3 (F.52): each declared optional field `x?: T` of a
/// record gets its flags as real fields right after it, `has_x: Bool =
/// false` and, for `x?: T clearable`, `clear_x: Bool = false`: the slots
/// a hand-written presence pair or triple has (spec/api.md § Codecs), so
/// the codecs, the description and the digest read one shape. A flag
/// the record declares itself beside its optional field is refused: the
/// name is one slot (GH #1141), and the mark already declares it.
fn synthesize_optional_flags(fields: Vec<StructField>) -> Result<Vec<StructField>, Diag> {
    if !fields.iter().any(|f| matches!(f.optional, FieldOptional::Declared { .. })) {
        return Ok(fields);
    }
    for f in &fields {
        let FieldOptional::Declared { clearable } = f.optional else { continue };
        let x = &f.name.name;
        let mut flags = vec![format!("has_{x}")];
        if clearable {
            flags.push(format!("clear_{x}"));
        }
        for flag in &flags {
            if let Some(dup) = fields.iter().find(|g| g.name.name == *flag) {
                let mark = if flag.starts_with("has_") { format!("`{x}?`") } else { format!("`{x}?: … clearable`") };
                return Err(Diag::parse(
                    dup.name.span,
                    format!(
                        "field `{flag}` is already declared by {mark}: an optional field's flag is \
                         synthesized beside it, so drop this declaration (or write the pair by hand, \
                         without the `?`)"
                    ),
                )
                .with_related(f.name.span, "the optional field that declares it"));
            }
        }
    }
    let mut out = Vec::with_capacity(fields.len() + 2);
    for f in fields {
        let declared = match f.optional {
            FieldOptional::Declared { clearable } => Some((f.name.clone(), f.span, clearable)),
            _ => None,
        };
        out.push(f);
        let Some((x, span, clearable)) = declared else { continue };
        let flag = |name: String, optional: FieldOptional| StructField {
            doc: crate::ast::Doc::NONE,
            name: Ident::new(name, x.span),
            ty: TypeExpr::Primitive(PrimType::Bool, x.span),
            default: Some(Expr::Literal(Literal::Bool(false), x.span)),
            tag: None,
            indexed_by: None,
            map_value: None,
            optional,
            span,
        };
        out.push(flag(format!("has_{}", x.name), FieldOptional::Presence));
        if clearable {
            out.push(flag(format!("clear_{}", x.name), FieldOptional::Clear));
        }
    }
    Ok(out)
}


/// F.55: perspectives (`perspective P { … }`, `serves P`, `perspective(P)`,
/// `reperspective`) were removed. A program that still writes one gets this
/// at the word that opened it, naming what replaces it.
fn removed_perspective(span: Span, what: &str) -> Diag {
    Diag::parse(
        span,
        format!(
            "{what}: perspectives were removed (spec/decisions.md F.55); declare an \
             `interface` and take it as a param, generic where the implementation's \
             type matters; `reperspective` has no replacement"
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::lex;

    fn parse_str(s: &str) -> Result<Program, Vec<Diag>> {
        let tokens = lex(s)?;
        parse(tokens, s)
    }

    #[test]
    fn parse_hello_world() {
        let src = r#"
locus HelloL {
    params {
        greeting: string = "hello, world";
    }
    birth() {
        println(self.greeting);
    }
}

fn main() {
    HelloL { };
}
"#;
        let prog = parse_str(src).expect("parse failed");
        assert_eq!(prog.items.len(), 2);
        match &prog.items[0] {
            TopDecl::Locus(l) => {
                assert_eq!(l.name.name, "HelloL");
                assert_eq!(l.members.len(), 2);
            }
            _ => panic!("expected locus"),
        }
        match &prog.items[1] {
            TopDecl::Fn(f) => {
                assert_eq!(f.name.name, "main");
            }
            _ => panic!("expected fn"),
        }
    }

    /// Friction sweep 2026-10-12: every contextual keyword (the
    /// lifecycle, closure, recovery, locus-member, contract, bus
    /// and statement words) is a name wherever a name is
    /// written: a type field, a params field, a parameter, a local, an
    /// enum variant, a struct-literal field, a member read and — but for
    /// the recovery words — a free fn.
    #[test]
    fn contextual_keywords_are_names_in_every_name_position() {
        const WORDS: &[&str] = &[
            "params", "contract", "bus", "capacity", "as_parent_for",
            "indexed_by", "birth", "accept", "release", "run", "drain",
            "dissolve", "on_failure", "projection", "rich", "chunked", "recognition", "tier",
            "closure", "epoch", "persists_through", "resets_on",
            "resets_per_epoch", "restart", "restart_in_place", "quarantine",
            "reorganize", "bubble", "expose", "consume", "inferred",
            "subscribe", "publish", "on", "of", "yield", "terminate",
            "where",
        ];
        for w in WORDS {
            assert!(
                crate::keywords::CONTEXTUAL_KEYWORDS.contains(w),
                "`{w}` is listed as contextual"
            );
            let free_fn = if crate::ast::RecoveryOp::from_word(w).is_some() {
                String::new()
            } else {
                format!("fn {w}(x: Int) -> Int {{ return x; }}\n")
            };
            let src = format!(
                "type R {{ {w}: Int; }}\n\
                 type E = enum {{ {w}, other }};\n\
                 locus L {{ params {{ {w}: Int = 0; }} \
                 fn get({w}: Int) -> Int {{ let {w} = {w} + self.{w}; return {w}; }} }}\n\
                 {free_fn}\
                 fn main() {{ let r = R {{ {w}: 1 }}; let {w} = r.{w}; println({w}); }}\n"
            );
            if let Err(errs) = parse_str(&src) {
                panic!("`{w}` as a name failed to parse: {errs:?}\n{src}");
            }
        }
    }

    #[test]
    fn a_hook_word_still_introduces_its_hook() {
        let prog = parse_str(
            "locus L { run() { } on_failure(c: L) { restart(c) for 3; bubble(c); } \
             closure k { epoch tick; persists_through(restart); } }",
        )
        .expect("hooks parse");
        let TopDecl::Locus(l) = &prog.items[0] else { panic!("locus") };
        assert!(l.members.iter().any(|m| matches!(m, LocusMember::Lifecycle(_))));
        assert!(l.members.iter().any(|m| matches!(m, LocusMember::Failure(_))));
        assert!(l.members.iter().any(|m| matches!(m, LocusMember::Closure(_))));
    }

    #[test]
    fn a_locus_method_named_like_a_hook_is_refused() {
        for (w, says) in [
            ("run", "lifecycle hook"),
            ("accept", "lifecycle hook"),
            ("on_failure", "failure handler"),
        ] {
            let errs = parse_str(&format!("locus L {{ fn {w}() {{ }} }}"))
                .unwrap_err();
            assert_eq!(errs.len(), 1, "one diagnostic; got: {errs:?}");
            let msg = &errs[0].message;
            assert!(msg.contains(&format!("cannot be named `{w}`")), "got: {msg}");
            assert!(msg.contains(says), "got: {msg}");
        }
    }

    #[test]
    fn a_free_fn_named_like_a_recovery_statement_is_refused() {
        let errs = parse_str("fn restart(x: Int) { }").unwrap_err();
        assert_eq!(errs.len(), 1, "one diagnostic; got: {errs:?}");
        assert!(errs[0].message.contains("recovery statement"), "{errs:?}");
        // A locus method of the name is reached through a receiver.
        parse_str("locus L { fn restart() { } }").expect("method parses");
    }

    #[test]
    fn let_with_reserved_keyword_names_the_keyword() {
        let errs = parse_str("fn main() { let match = 1; }").unwrap_err();
        assert_eq!(errs.len(), 1, "one diagnostic; got: {errs:?}");
        let msg = &errs[0].message;
        assert!(msg.contains("`match`"), "got: {msg}");
        assert!(msg.contains("is a reserved word"), "got: {msg}");
        assert!(!msg.contains("lifecycle"), "got: {msg}");
    }

    #[test]
    fn let_with_non_keyword_token_keeps_debug_fallback() {
        // `let 5 = 1;` parses since GH #1995 E3 (a literal is a pattern,
        // which the check refuses as one that can fail to match); a token
        // that begins no pattern still takes the fallback
        let errs = parse_str("fn main() { let + = 1; }").unwrap_err();
        let msg = &errs[0].message;
        assert!(msg.contains("got"), "got: {msg}");
        assert!(!msg.contains("reserved"), "got: {msg}");
    }

    // === v1.x-FORM-1 PR1 tests ============================

    #[test]
    fn parse_form_annotation_no_args() {
        let src = r#"
@form(vec)
locus ItemListL {
    capacity { heap items of Int; }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        match &prog.items[0] {
            TopDecl::Locus(l) => {
                let form = l.form.as_ref().expect("expected form annotation");
                assert_eq!(form.name.name, "vec");
                assert!(form.args.is_empty());
            }
            _ => panic!("expected locus"),
        }
    }

    #[test]
    fn parse_form_annotation_with_args() {
        let src = r#"
@form(ring_buffer, cap = 64)
locus RecentL {
    capacity { pool history of Int; }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        match &prog.items[0] {
            TopDecl::Locus(l) => {
                let form = l.form.as_ref().expect("expected form annotation");
                assert_eq!(form.name.name, "ring_buffer");
                assert_eq!(form.args.len(), 1);
                assert_eq!(form.args[0].name.name, "cap");
            }
            _ => panic!("expected locus"),
        }
    }

    #[test]
    fn parse_form_rejects_non_locus_target() {
        let src = r#"
@form(vec)
fn not_a_locus() { }
"#;
        let err = parse_str(src).expect_err("expected parse error");
        let msg = format!("{:?}", err);
        assert!(
            msg.contains("expected `locus`"),
            "wrong error: {}",
            msg
        );
    }

    #[test]
    fn parse_form_rejects_unknown_at_keyword() {
        let src = r#"
@derive(vec)
locus L { }
"#;
        let err = parse_str(src).expect_err("expected parse error");
        let msg = format!("{:?}", err);
        assert!(
            msg.contains("expected `form`"),
            "wrong error: {}",
            msg
        );
    }

    // === F.32-2 v0.2 @locality annotation tests ===========

    #[test]
    fn parse_locality_annotation_each_tier() {
        for (spelling, want) in [
            ("L1", LocalityTier::L1),
            ("L2", LocalityTier::L2),
            ("L3", LocalityTier::L3),
            ("any", LocalityTier::Any),
        ] {
            let src = format!(
                "@locality({spelling}) locus L {{ }}",
                spelling = spelling
            );
            let prog = parse_str(&src).expect("parse failed");
            match &prog.items[0] {
                TopDecl::Locus(l) => {
                    let loc = l
                        .locality
                        .as_ref()
                        .unwrap_or_else(|| panic!("expected locality for {}", spelling));
                    assert_eq!(loc.tier, want, "wrong tier for {}", spelling);
                }
                _ => panic!("expected locus for {}", spelling),
            }
        }
    }

    #[test]
    fn parse_locality_stacks_with_form() {
        let src = r#"
type Entry { k: Int; v: Int; }
@form(hashmap, sync = lockfree, cap = 64)
@locality(L2)
locus Reg {
    capacity { pool entries of Entry indexed_by k; }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        match &prog.items[1] {
            TopDecl::Locus(l) => {
                assert!(l.form.is_some(), "expected form");
                assert_eq!(
                    l.locality.as_ref().expect("expected locality").tier,
                    LocalityTier::L2,
                );
            }
            _ => panic!("expected locus"),
        }
    }

    #[test]
    fn parse_locality_stack_order_is_either() {
        // @form before @locality and @locality before @form
        // are both valid stackings.
        for src in [
            r#"
type E { k: Int; v: Int; }
@locality(L1)
@form(hashmap, sync = lockfree, cap = 8)
locus R { capacity { pool entries of E indexed_by k; } }
"#,
            r#"
type E { k: Int; v: Int; }
@form(hashmap, sync = lockfree, cap = 8)
@locality(L1)
locus R { capacity { pool entries of E indexed_by k; } }
"#,
        ] {
            let prog = parse_str(src).expect("parse failed");
            match &prog.items[1] {
                TopDecl::Locus(l) => {
                    assert!(l.form.is_some());
                    assert_eq!(
                        l.locality.as_ref().unwrap().tier,
                        LocalityTier::L1
                    );
                }
                _ => panic!("expected locus"),
            }
        }
    }

    #[test]
    fn parse_locality_rejects_unknown_tier() {
        let src = "@locality(L4) locus L { }";
        let err = parse_str(src).expect_err("expected parse error");
        let msg = format!("{:?}", err);
        assert!(
            msg.contains("unknown locality tier"),
            "wrong error: {}",
            msg
        );
    }

    #[test]
    fn parse_locality_rejects_duplicate() {
        let src = "@locality(L1) @locality(L2) locus L { }";
        let err = parse_str(src).expect_err("expected parse error");
        let msg = format!("{:?}", err);
        assert!(
            msg.contains("duplicate `@locality"),
            "wrong error: {}",
            msg
        );
    }

    #[test]
    fn parse_locality_main_locus_works() {
        // Annotations must precede the `main` contextual
        // keyword too.
        let src = r#"
@locality(L2)
main locus App {
    run() { }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        match &prog.items[0] {
            TopDecl::Locus(l) => {
                assert!(l.is_main);
                assert_eq!(
                    l.locality.as_ref().unwrap().tier,
                    LocalityTier::L2
                );
            }
            _ => panic!("expected locus"),
        }
    }

    // === GH #18 item 1: @bounded / @unbounded =============

    #[test]
    fn parse_bounded_locus() {
        let src = "@bounded locus L { run() { } }";
        let prog = parse_str(src).expect("parse failed");
        match &prog.items[0] {
            TopDecl::Locus(l) => assert!(l.bounded, "@bounded not recorded"),
            _ => panic!("expected locus"),
        }
    }

    #[test]
    fn parse_bounded_stacks_with_form() {
        // Order-independent stacking, like @locality + @form.
        let src = "@form(vec) @bounded locus L { }";
        let prog = parse_str(src).expect("parse failed");
        match &prog.items[0] {
            TopDecl::Locus(l) => {
                assert!(l.bounded);
                assert!(l.form.is_some());
            }
            _ => panic!("expected locus"),
        }
    }

    #[test]
    fn parse_bounded_rejects_duplicate() {
        let err = parse_str("@bounded @bounded locus L { }")
            .expect_err("expected parse error");
        assert!(format!("{:?}", err).contains("duplicate `@bounded"));
    }

    #[test]
    fn parse_unbounded_free_fn() {
        let src = "@unbounded fn build() { }";
        let prog = parse_str(src).expect("parse failed");
        match &prog.items[0] {
            TopDecl::Fn(f) => assert!(f.unbounded, "@unbounded not recorded"),
            _ => panic!("expected fn"),
        }
    }

    #[test]
    fn parse_unbounded_method_and_lifecycle() {
        let src = r#"
@bounded locus L {
    @unbounded fn handle() { }
    @unbounded run() { }
    fn plain() { }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let TopDecl::Locus(l) = &prog.items[0] else {
            panic!("expected locus");
        };
        let mut saw_unbounded_fn = false;
        let mut saw_unbounded_run = false;
        let mut saw_plain_fn = false;
        for m in &l.members {
            match m {
                LocusMember::Fn(f) if f.name.name == "handle" => {
                    assert!(f.unbounded);
                    saw_unbounded_fn = true;
                }
                LocusMember::Fn(f) if f.name.name == "plain" => {
                    assert!(!f.unbounded);
                    saw_plain_fn = true;
                }
                LocusMember::Lifecycle(lc)
                    if matches!(lc.kind, LifecycleKind::Run) =>
                {
                    assert!(lc.unbounded);
                    saw_unbounded_run = true;
                }
                _ => {}
            }
        }
        assert!(saw_unbounded_fn && saw_unbounded_run && saw_plain_fn);
    }

    #[test]
    fn parse_unbounded_rejects_non_fn_target() {
        // `@unbounded` is fn/lifecycle-only — on a locus it's rejected and
        // the diagnostic points at `@bounded` as the opt-in instead.
        let err = parse_str("@unbounded locus L { }")
            .expect_err("expected parse error");
        let msg = format!("{:?}", err);
        assert!(
            msg.contains("opts in with `@bounded`"),
            "wrong error: {msg}"
        );
    }

    /// GH #723: `@unbounded` and an effect assertion are orthogonal
    /// contracts and stack on one fn in EITHER order. Each decorator
    /// used to parse the `fn` itself and return, so the second one met
    /// a parser already past the point where an `@` was admissible —
    /// both orders were parse errors, and a `@unbounded` method needed
    /// a free `@no_syscall` wrapper to carry both contracts.
    #[test]
    fn parse_unbounded_stacks_with_effect_assertions_either_order() {
        for src in [
            "@unbounded @no_syscall fn f() { }",
            "@no_syscall @unbounded fn f() { }",
        ] {
            let prog = parse_str(src).unwrap_or_else(|e| {
                panic!("{src} must parse, got {e:?}");
            });
            let TopDecl::Fn(f) = &prog.items[0] else {
                panic!("expected fn");
            };
            assert!(f.unbounded, "{src}: `@unbounded` lost");
            assert_eq!(
                f.effects,
                vec![EffectAssert::Forbid(vec![EffectClass::Syscall])],
                "{src}: the assertion was lost"
            );
            // Both decorators are on the record the coherence check
            // reads, in source order.
            let names: Vec<&str> =
                f.decorators.iter().map(|d| d.name.as_str()).collect();
            assert_eq!(names.len(), 2, "{src}: {names:?}");
            assert!(names.contains(&"unbounded") && names.contains(&"no_syscall"));
        }
    }

    /// A whole stack, in an order no single-slot parser could take —
    /// and on a METHOD, the placement the wrapper worked around.
    #[test]
    fn parse_full_decorator_stack_on_a_method() {
        let src = r#"
locus L {
    @no_syscall @unbounded @deterministic @budget(alloc_per_call = 3)
    fn handle() { }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let TopDecl::Locus(l) = &prog.items[0] else {
            panic!("expected locus");
        };
        let LocusMember::Fn(f) = &l.members[0] else {
            panic!("expected method");
        };
        assert!(f.unbounded);
        assert_eq!(f.budget, Some(3));
        assert_eq!(f.effects.len(), 2, "no_syscall + deterministic");
        assert_eq!(f.decorators.len(), 4);
    }

    /// A lifecycle hook still takes `@unbounded` and nothing else: it is
    /// one-shot (so a per-call ceiling has no calls to divide by) and
    /// `LifecycleDecl` carries the one flag rather than a stack.
    #[test]
    fn parse_lifecycle_hook_rejects_other_decorators() {
        let err = parse_str("locus L { @no_syscall @unbounded run() { } }")
            .expect_err("expected parse error");
        let msg = format!("{:?}", err);
        assert!(
            msg.contains("can't precede a lifecycle hook"),
            "wrong error: {msg}"
        );
        // …and a repeat on a hook is caught in the same place (a hook
        // has no decorator list for the check-time rule to read).
        let err = parse_str("locus L { @unbounded @unbounded run() { } }")
            .expect_err("expected parse error");
        let msg = format!("{:?}", err);
        assert!(
            msg.contains("duplicate `@unbounded` on a lifecycle hook"),
            "wrong error: {msg}"
        );
    }

    // === GH #1490: @bounded_by(<name>) ====================

    /// The messages of `src`'s parse refusal, one per line.
    fn refusal(src: &str) -> String {
        let err = parse_str(src).expect_err(src);
        err.iter().map(|d| d.message.as_str()).collect::<Vec<_>>().join("\n")
    }

    /// `@bounded_by(<name>)` records the name as written — an identifier
    /// or a dotted name, a keyword admitted as a segment — on a free fn,
    /// a method and a lifecycle hook, and stacks with the other fn
    /// contracts.
    #[test]
    fn parse_bounded_by_records_the_name() {
        let src = r#"
@bounded_by(record) fn mirror() { }
locus L {
    @no_syscall @bounded_by(open_requests) fn handle() { }
    @bounded_by(self.queue.len) run() { }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let TopDecl::Fn(f) = &prog.items[0] else { panic!("expected fn") };
        assert_eq!(f.bounded_by.as_deref(), Some("record"));
        assert!(!f.unbounded, "`@bounded_by` is not `@unbounded`");
        let names: Vec<&str> = f.decorators.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["bounded_by"]);
        let TopDecl::Locus(l) = &prog.items[1] else { panic!("expected locus") };
        let LocusMember::Fn(h) = &l.members[0] else { panic!("expected method") };
        assert_eq!(h.bounded_by.as_deref(), Some("open_requests"));
        assert_eq!(h.effects.len(), 1, "stacks with `@no_syscall`");
        let LocusMember::Lifecycle(lc) = &l.members[1] else { panic!("expected hook") };
        assert_eq!(lc.bounded_by.as_deref(), Some("self.queue.len"));
        assert!(!lc.unbounded);
    }

    /// One argument, a name: a missing or empty argument, two of them,
    /// or something that is not a name is refused, and the refusal
    /// says what to write.
    #[test]
    fn parse_bounded_by_refuses_a_missing_or_malformed_argument() {
        for src in [
            "@bounded_by fn f() { }",
            "@bounded_by() fn f() { }",
            "@bounded_by(a, b) fn f() { }",
            "@bounded_by(1) fn f() { }",
            "@bounded_by(a.) fn f() { }",
            "@bounded_by(\"record\") fn f() { }",
            "locus L { @bounded_by run() { } }",
        ] {
            let msg = refusal(src);
            assert!(msg.contains("`@bounded_by` takes one argument"), "{src}: wrong error: {msg}");
        }
    }

    /// A hook carries the flag and the bound, not a decorator list, so
    /// its repeat and the `@unbounded` pair are refused where it parses.
    #[test]
    fn parse_bounded_by_on_a_hook_refuses_a_repeat_and_unbounded() {
        let msg = refusal("locus L { @bounded_by(a) @bounded_by(b) run() { } }");
        assert!(msg.contains("duplicate `@bounded_by` on a lifecycle hook"), "wrong error: {msg}");
        for src in [
            "locus L { @unbounded @bounded_by(a) run() { } }",
            "locus L { @bounded_by(a) @unbounded run() { } }",
        ] {
            let msg = refusal(src);
            assert!(
                msg.contains("`@unbounded` and `@bounded_by(...)` on this hook")
                    && msg.contains("Keep `@bounded_by(<name>)` when you know"),
                "{src}: wrong error: {msg}"
            );
        }
        let msg = refusal("locus L { @hot @bounded_by(a) run() { } }");
        assert!(msg.contains("a hook takes `@unbounded` or `@bounded_by(<name>)`"), "wrong error: {msg}");
    }

    // === Lever 2: @budget(alloc_per_call = N) =============

    #[test]
    fn parse_budget_free_fn() {
        let src = "@budget(alloc_per_call = 0) fn hot() { }";
        let prog = parse_str(src).expect("parse failed");
        match &prog.items[0] {
            TopDecl::Fn(f) => assert_eq!(f.budget, Some(0)),
            _ => panic!("expected fn"),
        }
    }

    #[test]
    fn parse_budget_nonzero_free_fn() {
        let src = "@budget(alloc_per_call = 3) fn warm() { }";
        let prog = parse_str(src).expect("parse failed");
        match &prog.items[0] {
            TopDecl::Fn(f) => assert_eq!(f.budget, Some(3)),
            _ => panic!("expected fn"),
        }
    }

    #[test]
    fn parse_budget_method() {
        let src = r#"
locus L {
    @budget(alloc_per_call = 0) fn on_msg() { }
    fn plain() { }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let TopDecl::Locus(l) = &prog.items[0] else {
            panic!("expected locus");
        };
        let mut saw_budgeted = false;
        let mut saw_plain = false;
        for m in &l.members {
            if let LocusMember::Fn(f) = m {
                match f.name.name.as_str() {
                    "on_msg" => {
                        assert_eq!(f.budget, Some(0));
                        saw_budgeted = true;
                    }
                    "plain" => {
                        assert_eq!(f.budget, None);
                        saw_plain = true;
                    }
                    _ => {}
                }
            }
        }
        assert!(saw_budgeted && saw_plain);
    }

    #[test]
    fn parse_budget_accepts_a_user_class_dimension() {
        // #382 phase 3: an unknown key is no longer a parse error —
        // it interns as a USER effect-class dimension
        // (`@budget(llm = 1)`), and an undeclared class is rejected
        // at typecheck with a did-you-mean (the same
        // declaration-required split as `@effects(...)` references).
        let prog = parse_str("@budget(bytes_per_call = 8) fn f() { }")
            .expect("user-class budget keys parse");
        let TopDecl::Fn(f) = &prog.items[0] else {
            panic!("expected fn")
        };
        assert!(
            matches!(
                f.quantities.as_slice(),
                [(QuantDim::UserClass(_), 8)]
            ),
            "the key must intern as a user-class dimension: {:?}",
            f.quantities
        );
        // A BUILT-IN class as a key stays an error — the counted
        // built-ins keep their own spellings.
        let err = parse_str("@budget(syscall = 1) fn f() { }")
            .expect_err("expected parse error");
        assert!(format!("{:?}", err).contains("built-in effect class"));
    }

    #[test]
    fn parse_budget_requires_integer() {
        let err = parse_str("@budget(alloc_per_call = foo) fn f() { }")
            .expect_err("expected parse error");
        assert!(format!("{:?}", err).contains("integer"));
    }

    #[test]
    fn parse_budget_rejects_locus_target() {
        let err = parse_str("@budget(alloc_per_call = 0) locus L { }")
            .expect_err("expected parse error");
        assert!(format!("{:?}", err).contains("fn"));
    }

    #[test]
    fn parse_unbounded_rejects_stacking_with_form() {
        // Stacked after another locus annotation, the fn-only guard fires.
        let err = parse_str("@form(vec) @unbounded locus L { }")
            .expect_err("expected parse error");
        assert!(
            format!("{:?}", err).contains("@unbounded` is fn-only"),
            "wrong error"
        );
    }

    #[test]
    fn parse_fallible_marker() {
        let src = r#"
type ParseError { message: string; }

fn parse_int(s: string) -> Int fallible(ParseError) {
    return 0;
}
"#;
        let prog = parse_str(src).expect("parse failed");
        // items[0] = type, items[1] = fn
        match &prog.items[1] {
            TopDecl::Fn(f) => {
                assert_eq!(f.name.name, "parse_int");
                let payload = f.fallible.as_ref().expect("expected fallible marker");
                match payload {
                    TypeExpr::Named { path, .. } => {
                        assert_eq!(path.segments[0].name, "ParseError");
                    }
                    _ => panic!("expected named payload type, got {:?}", payload),
                }
            }
            _ => panic!("expected fn"),
        }
    }

    #[test]
    fn parse_fallible_without_return_type() {
        // `-> T` is optional; `fallible(E)` can stand alone.
        let src = r#"
type E { }

fn f() fallible(E) {
    return;
}
"#;
        let prog = parse_str(src).expect("parse failed");
        match &prog.items[1] {
            TopDecl::Fn(f) => {
                assert!(f.ret.is_none());
                assert!(f.fallible.is_some());
            }
            _ => panic!("expected fn"),
        }
    }

    #[test]
    fn parse_fallible_as_ident_outside_fn_signature() {
        // `fallible` is contextual — usable as an ordinary
        // identifier outside fn signature return position.
        let src = r#"
fn main() {
    let fallible = 42;
}
"#;
        parse_str(src).expect("parse failed");
    }

    #[test]
    fn parse_fail_stmt_inside_fallible_body() {
        let src = r#"
type E { code: Int; }

fn f() -> Int fallible(E) {
    fail E { code: 1 };
    return 0;
}
"#;
        let prog = parse_str(src).expect("parse failed");
        match &prog.items[1] {
            TopDecl::Fn(f) => {
                let body = &f.body;
                assert!(body.stmts.iter().any(|s| matches!(s, Stmt::Fail { .. })));
            }
            _ => panic!("expected fn"),
        }
    }

    #[test]
    fn parse_fail_as_ident_outside_fallible_body() {
        // Outside a fallible fn, `fail` lexes as ident and the
        // parser treats it as an ordinary name.
        let src = r#"
fn main() {
    let fail = 42;
}
"#;
        parse_str(src).expect("parse failed");
    }

    #[test]
    fn parse_or_raise_disposition() {
        let src = r#"
type E { }
fn get(i: Int) -> Int fallible(E) { return 0; }

fn main() {
    let v = get(0) or raise;
}
"#;
        let prog = parse_str(src).expect("parse failed");
        match &prog.items[2] {
            TopDecl::Fn(f) => {
                let stmt = &f.body.stmts[0];
                match stmt {
                    Stmt::Let { value, .. } => match value {
                        Expr::Or {
                            disposition: OrDisposition::Raise(_),
                            ..
                        } => {}
                        other => panic!("expected raise disposition, got {:?}", other),
                    },
                    _ => panic!("expected let"),
                }
            }
            _ => panic!("expected fn"),
        }
    }

    #[test]
    fn parse_or_substitute_disposition() {
        let src = r#"
type E { }
fn get(i: Int) -> Int fallible(E) { return 0; }

fn main() {
    let v = get(0) or 99;
}
"#;
        let prog = parse_str(src).expect("parse failed");
        match &prog.items[2] {
            TopDecl::Fn(f) => match &f.body.stmts[0] {
                Stmt::Let {
                    value:
                        Expr::Or {
                            disposition: OrDisposition::Substitute(rhs),
                            ..
                        },
                    ..
                } => {
                    assert!(matches!(rhs.as_ref(), Expr::Literal(Literal::Int(99), _)));
                }
                _ => panic!("expected substitute(99) disposition"),
            },
            _ => panic!("expected fn"),
        }
    }

    #[test]
    fn parse_or_handler_call_with_err_binding() {
        // `err` is just an ident in the AST; typecheck (PR2) is
        // responsible for binding it to the payload. Parser
        // accepts any expression on the substitute RHS.
        let src = r#"
type E { msg: string; }
fn get(i: Int) -> Int fallible(E) { return 0; }
fn handle(err: E) -> Int { return -1; }

fn main() {
    let v = get(0) or handle(err);
}
"#;
        parse_str(src).expect("parse failed");
    }

    #[test]
    fn parse_or_right_associative_chain() {
        // a() or b() or raise → a() or (b() or raise)
        let src = r#"
type E { }
fn a() -> Int fallible(E) { return 0; }
fn b() -> Int fallible(E) { return 0; }

fn main() {
    let v = a() or b() or raise;
}
"#;
        let prog = parse_str(src).expect("parse failed");
        // Walk: outer is Or { inner: a(), disposition: Substitute(Or { inner: b(), disposition: Raise }) }
        // items[0]=type, items[1]=fn a, items[2]=fn b, items[3]=main
        match &prog.items[3] {
            TopDecl::Fn(f) => match &f.body.stmts[0] {
                Stmt::Let {
                    value:
                        Expr::Or {
                            disposition: OrDisposition::Substitute(rhs),
                            ..
                        },
                    ..
                } => match rhs.as_ref() {
                    Expr::Or {
                        disposition: OrDisposition::Raise(_),
                        ..
                    } => {}
                    other => panic!("inner should be raise disposition, got {:?}", other),
                },
                _ => panic!("expected outer substitute(inner) disposition"),
            },
            _ => panic!("expected fn"),
        }
    }

    #[test]
    fn parse_or_as_ident_in_non_postfix_position() {
        // `or` is contextual — usable as an ordinary
        // identifier when not in postfix-on-expression position.
        let src = r#"
fn main() {
    let or = 5;
}
"#;
        parse_str(src).expect("parse failed");
    }

    // === v1.x-3 recognition sub-mode parser tests ==========

    fn parse_locus_recognition(src: &str) -> ProjectionClass {
        let prog = parse_str(src).expect("parse failed");
        let l = match &prog.items[0] {
            TopDecl::Locus(l) => l,
            other => panic!("expected locus, got {:?}", other),
        };
        for ann in &l.annotations {
            if let LocusAnnotation::Projection(pc) = ann {
                return *pc;
            }
        }
        panic!("no projection annotation found");
    }

    #[test]
    fn parse_recognition_fixed_cell() {
        let pc = parse_locus_recognition(
            r#"
locus L : projection recognition(cap=4, fixed_cell) {
    accept(c: ChildL) { }
}
locus ChildL { }
"#,
        );
        match pc {
            ProjectionClass::Recognition(Some(p)) => {
                assert_eq!(p.cap, 4);
                assert_eq!(p.sub_mode, RecognitionSubMode::FixedCell);
            }
            other => panic!("expected Recognition(Some), got {:?}", other),
        }
    }

    #[test]
    fn parse_recognition_shared_slab() {
        let pc = parse_locus_recognition(
            r#"
locus L : projection recognition(cap=8, shared_slab) {
    accept(c: ChildL) { }
}
locus ChildL { }
"#,
        );
        match pc {
            ProjectionClass::Recognition(Some(p)) => {
                assert_eq!(p.cap, 8);
                assert_eq!(p.sub_mode, RecognitionSubMode::SharedSlab);
            }
            other => panic!("expected Recognition(Some), got {:?}", other),
        }
    }

    #[test]
    fn parse_recognition_spillover() {
        let pc = parse_locus_recognition(
            r#"
locus L : projection recognition(cap=2, spillover) {
    accept(c: ChildL) { }
}
locus ChildL { }
"#,
        );
        match pc {
            ProjectionClass::Recognition(Some(p)) => {
                assert_eq!(p.cap, 2);
                assert_eq!(p.sub_mode, RecognitionSubMode::Spillover);
            }
            other => panic!("expected Recognition(Some), got {:?}", other),
        }
    }

    #[test]
    fn parse_recognition_summary_only() {
        let pc = parse_locus_recognition(
            r#"
locus L : projection recognition(cap=16, summary_only) {
    accept(c: ChildL) { }
}
locus ChildL { }
"#,
        );
        match pc {
            ProjectionClass::Recognition(Some(p)) => {
                assert_eq!(p.cap, 16);
                assert_eq!(p.sub_mode, RecognitionSubMode::SummaryOnly);
            }
            other => panic!("expected Recognition(Some), got {:?}", other),
        }
    }

    #[test]
    fn parse_recognition_bare_rejected() {
        // v1.x-3 forcing function: bare `: projection recognition`
        // is a parse error, not a class with a default sub-mode.
        let src = r#"
locus L : projection recognition {
    accept(c: ChildL) { }
}
locus ChildL { }
"#;
        let diags = parse_str(src).expect_err("bare recognition must reject");
        let msg = diags
            .iter()
            .map(|d| d.message.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            msg.contains("requires a sub-mode commitment"),
            "diag should explain the forcing function, got: {msg}"
        );
    }

    #[test]
    fn parse_recognition_missing_sub_mode_rejected() {
        // `cap=N` alone (no sub-mode argument) is also rejected.
        let src = r#"
locus L : projection recognition(cap=4) {
    accept(c: ChildL) { }
}
locus ChildL { }
"#;
        let diags = parse_str(src).expect_err("missing sub-mode must reject");
        let msg = diags
            .iter()
            .map(|d| d.message.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        // Either the `,` between cap and sub-mode or the closing
        // paren without sub-mode is reported — accept either as
        // long as we got a parse error rooted in the missing arg.
        assert!(
            !msg.is_empty(),
            "expected non-empty parse diag for missing sub-mode"
        );
    }

    #[test]
    fn parse_recognition_unknown_sub_mode_rejected() {
        let src = r#"
locus L : projection recognition(cap=4, fancy_mode) {
    accept(c: ChildL) { }
}
locus ChildL { }
"#;
        let diags = parse_str(src).expect_err("unknown sub-mode must reject");
        let msg = diags
            .iter()
            .map(|d| d.message.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            msg.contains("unknown recognition sub-mode"),
            "diag should name the unknown sub-mode, got: {msg}"
        );
    }

    #[test]
    fn parse_recognition_zero_cap_rejected() {
        let src = r#"
locus L : projection recognition(cap=0, fixed_cell) {
    accept(c: ChildL) { }
}
locus ChildL { }
"#;
        let diags =
            parse_str(src).expect_err("cap=0 must reject (positive int literal)");
        let msg = diags
            .iter()
            .map(|d| d.message.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            msg.contains("`cap` must be a positive integer"),
            "diag should report cap must be positive, got: {msg}"
        );
    }

    // === v1.x-IMPORT PR1 tests ============================
    //
    // Forcing-function rule: `import "path";` requires `as <alias>`.
    // Same discipline as v1.x-3 (no default sub-mode on `recognition`)
    // and v1.x-FORM-2 (locus methods can't declare `fallible(E)`):
    // the user names the namespace at the import site.

    #[test]
    fn parse_import_with_alias_ok() {
        let src = r#"
import "lib/foo" as foo;

fn main() { }
"#;
        let prog = parse_str(src).expect("parse failed");
        assert_eq!(prog.imports.len(), 1);
        assert_eq!(prog.imports[0].path, "lib/foo");
        assert_eq!(prog.imports[0].alias.as_deref(), Some("foo"));
    }

    #[test]
    fn parse_import_list_names_and_renames() {
        let src = r#"
import "../store" as st { ModelRow, Names as StoreNames, };

fn main() { }
"#;
        let prog = parse_str(src).expect("parse failed");
        let items = &prog.imports[0].items;
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name.name, "ModelRow");
        assert!(items[0].rename.is_none());
        assert_eq!(items[0].local().name, "ModelRow");
        assert_eq!(items[1].name.name, "Names");
        assert_eq!(items[1].local().name, "StoreNames");
        assert!(prog.imports[0].span.end.as_usize() > items[1].span.end.as_usize());
    }

    #[test]
    fn parse_import_list_refuses_a_glob_and_an_empty_list() {
        let glob = parse_str("import \"../store\" as st { * };\nfn main() { }\n")
            .expect_err("a glob is refused");
        assert!(glob.iter().any(|d| d.message.contains("there is no glob")), "{glob:?}");
        let empty = parse_str("import \"../store\" as st { };\nfn main() { }\n")
            .expect_err("an empty list is refused");
        assert!(empty.iter().any(|d| d.message.contains("names nothing")), "{empty:?}");
    }

    #[test]
    fn parse_import_rejects_bare() {
        let src = r#"
import "lib/foo";

fn main() { }
"#;
        let diags = parse_str(src).expect_err("bare import must reject");
        let msg = diags
            .iter()
            .map(|d| d.message.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            msg.contains("must declare an alias"),
            "diag should explain the alias requirement, got: {msg}"
        );
        assert!(
            msg.contains("lib/foo"),
            "diag should quote the offending path, got: {msg}"
        );
    }

    #[test]
    fn parse_import_rejects_missing_alias_ident() {
        let src = r#"
import "lib/foo" as ;

fn main() { }
"#;
        let diags =
            parse_str(src).expect_err("missing alias ident must reject");
        let msg = diags
            .iter()
            .map(|d| d.message.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            msg.contains("import alias"),
            "diag should mention the missing alias identifier, got: {msg}"
        );
    }

    #[test]
    fn parse_import_after_top_decl_errors_and_terminates() {
        // Regression: an `import` placed after any top-level decl
        // used to wedge the parser in an unbounded-allocation loop
        // (recover_to_top_level treated `Import` as a stop token,
        // so the second `parse_program` loop kept failing on the
        // same import token and pushing a Diag forever — surfaced
        // as a ~27 GB OOM on real-world source).
        let src = r#"
type Foo { x: Int; }
import "lib/foo" as foo;

fn main() { }
"#;
        let diags = parse_str(src)
            .expect_err("import after top decl must reject");
        let msg = diags
            .iter()
            .map(|d| d.message.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            msg.contains("must appear before any top-level declaration"),
            "diag should explain the ordering rule, got: {msg}"
        );
    }

    // === v1.x-FORM-4 PR1 tests ===========================
    //
    // Capacity-slot `indexed_by <fieldname>` clause. Parser-
    // level only — typecheck enforcement that `indexed_by` is
    // meaningful only on `@form(hashmap)` lands in PR2.

    #[test]
    fn parse_indexed_by_clause() {
        let src = r#"
@form(hashmap)
locus Registry {
    capacity { pool entries of Entry indexed_by name; }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let cap = match &prog.items[0] {
            TopDecl::Locus(l) => l.members.iter().find_map(|m| match m {
                LocusMember::Capacity(c) => Some(c),
                _ => None,
            }).expect("capacity block"),
            _ => panic!("expected locus"),
        };
        let slot = &cap.slots[0];
        assert_eq!(slot.name.name, "entries");
        assert_eq!(slot.kind, CapacitySlotKind::Pool);
        assert_eq!(slot.indexed_by.as_ref().map(|i| i.name.as_str()), Some("name"));
        assert!(slot.as_parent_for.is_none());
    }

    #[test]
    fn parse_slot_without_indexed_by_clause() {
        // Existing plain slots stay unchanged — indexed_by is None.
        let src = r#"
locus Bag {
    capacity { heap items of Int; }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let cap = match &prog.items[0] {
            TopDecl::Locus(l) => l.members.iter().find_map(|m| match m {
                LocusMember::Capacity(c) => Some(c),
                _ => None,
            }).expect("capacity block"),
            _ => panic!("expected locus"),
        };
        assert!(cap.slots[0].indexed_by.is_none());
    }

    #[test]
    fn parse_indexed_by_missing_ident_rejected() {
        let src = r#"
locus Registry {
    capacity { pool entries of Entry indexed_by ; }
}
"#;
        let diags =
            parse_str(src).expect_err("missing fieldname must reject");
        let msg = diags
            .iter()
            .map(|d| d.message.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            msg.contains("field name after `indexed_by`"),
            "diag should name the missing fieldname, got: {msg}"
        );
    }

    #[test]
    fn parse_indexed_by_outside_keyword_position_is_ident() {
        // `indexed_by` outside the slot clause position should
        // not lex as a keyword. We don't have a great place to
        // test "is an ident" without a synthetic decl, but we
        // can at least verify a normal slot decl after one
        // doesn't get confused. Smoke-test: two slots, first
        // uses indexed_by, second doesn't, both parse.
        let src = r#"
locus Two {
    capacity {
        pool keyed of Entry indexed_by name;
        heap log of Int;
    }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let cap = match &prog.items[0] {
            TopDecl::Locus(l) => l.members.iter().find_map(|m| match m {
                LocusMember::Capacity(c) => Some(c),
                _ => None,
            }).expect("capacity block"),
            _ => panic!("expected locus"),
        };
        assert_eq!(cap.slots.len(), 2);
        assert_eq!(cap.slots[0].indexed_by.as_ref().map(|i| i.name.as_str()), Some("name"));
        assert!(cap.slots[1].indexed_by.is_none());
    }

    // v1.x-VIOLATE (F.27) phase 2 — parser tests.

    #[test]
    fn parse_inline_closure_no_assertion() {
        let src = r#"
locus L {
    params { last_error: String = ""; }
    closure fatal_io { captures: last_error; epoch inline; }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let cl = match &prog.items[0] {
            TopDecl::Locus(l) => l.members.iter().find_map(|m| match m {
                LocusMember::Closure(c) => Some(c),
                _ => None,
            }).expect("closure decl"),
            _ => panic!("expected locus"),
        };
        assert_eq!(cl.name.name, "fatal_io");
        assert!(cl.assertion.is_none());
        assert_eq!(cl.clauses.len(), 2);
        let mut saw_captures = false;
        let mut saw_inline = false;
        for cls in &cl.clauses {
            match cls {
                ClosureClause::Captures(names) => {
                    assert_eq!(names.len(), 1);
                    assert_eq!(names[0].name, "last_error");
                    saw_captures = true;
                }
                ClosureClause::Epoch(EpochSpec::Inline) => {
                    saw_inline = true;
                }
                _ => panic!("unexpected clause: {:?}", cls),
            }
        }
        assert!(saw_captures && saw_inline);
    }

    #[test]
    fn parse_assertion_bearing_closure_still_works() {
        let src = r#"
locus L {
    params { x: Int = 0; }
    closure invariant { self.x ~~ self.x within 0; epoch tick; }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        match &prog.items[0] {
            TopDecl::Locus(l) => {
                let cl = l.members.iter().find_map(|m| match m {
                    LocusMember::Closure(c) => Some(c),
                    _ => None,
                }).expect("closure decl");
                assert!(cl.assertion.is_some());
            }
            _ => panic!("expected locus"),
        }
    }

    #[test]
    fn parse_violate_stmt_bare() {
        let src = r#"
locus L {
    params { x: Int = 0; }
    closure fatal { epoch inline; }
    fn step() { violate fatal; }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let f = match &prog.items[0] {
            TopDecl::Locus(l) => l.members.iter().find_map(|m| match m {
                LocusMember::Fn(f) => Some(f),
                _ => None,
            }).expect("fn"),
            _ => panic!("expected locus"),
        };
        assert!(matches!(
            f.body.stmts[0],
            Stmt::Violate { ref name, payload: None, .. } if name.name == "fatal"
        ));
    }

    #[test]
    fn parse_violate_stmt_with_payload() {
        let src = r#"
locus L {
    closure fatal { epoch inline; }
    fn step() { violate fatal with 42; }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let f = match &prog.items[0] {
            TopDecl::Locus(l) => l.members.iter().find_map(|m| match m {
                LocusMember::Fn(f) => Some(f),
                _ => None,
            }).expect("fn"),
            _ => panic!("expected locus"),
        };
        match &f.body.stmts[0] {
            Stmt::Violate { name, payload: Some(_), .. } => {
                assert_eq!(name.name, "fatal");
            }
            other => panic!("expected violate stmt with payload, got {:?}", other),
        }
    }

    #[test]
    fn parse_violate_as_ident_when_no_stmt_shape() {
        // `violate` outside the violate-stmt grammar lexes /
        // parses as an ordinary identifier. `let violate = 1;`
        // must remain admissible, as must `violate()` (call).
        let src = r#"
fn main() {
    let violate = 1;
    let _ = violate;
}
"#;
        parse_str(src).expect("parse failed");
    }

    #[test]
    fn parse_with_as_ident_outside_violate_stmt() {
        // `with` is no longer reserved; ordinary identifier
        // elsewhere.
        let src = r#"
fn main() {
    let with = 1;
    let _ = with;
}
"#;
        parse_str(src).expect("parse failed");
    }

    #[test]
    fn parse_binding_with_where_constraints() {
        // Form K (2026-05-20): the optional `where ...` clause
        // after a transport spec carries operational constraints.
        let src = r#"
type Ping { n: Int; }
topic Evt { payload: Ping; }

main locus App {
    bindings {
        Evt: unix("/tmp/evt.sock") where intra_machine, zero_copy;
    }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let locus = prog
            .items
            .iter()
            .find_map(|it| match it {
                TopDecl::Locus(l) if l.is_main => Some(l),
                _ => None,
            })
            .expect("main locus");
        let bb = locus
            .members
            .iter()
            .find_map(|m| match m {
                LocusMember::Bindings(b) => Some(b),
                _ => None,
            })
            .expect("bindings block");
        assert_eq!(bb.entries.len(), 1);
        let cs: Vec<BindingConstraint> = bb.entries[0]
            .constraints
            .iter()
            .map(|sc| sc.kind)
            .collect();
        assert_eq!(
            cs,
            vec![BindingConstraint::IntraMachine, BindingConstraint::ZeroCopy]
        );
    }

    #[test]
    fn parse_binding_without_constraints_keeps_empty_vec() {
        // Backwards-compat: a binding entry with no `where`
        // clause parses to `constraints: vec![]`. Existing
        // bindings tests rely on this.
        let src = r#"
type Ping { n: Int; }
topic Evt { payload: Ping; }

main locus App {
    bindings {
        Evt: unix("/tmp/evt.sock");
    }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let locus = prog
            .items
            .iter()
            .find_map(|it| match it {
                TopDecl::Locus(l) if l.is_main => Some(l),
                _ => None,
            })
            .expect("main locus");
        let bb = locus
            .members
            .iter()
            .find_map(|m| match m {
                LocusMember::Bindings(b) => Some(b),
                _ => None,
            })
            .expect("bindings block");
        assert!(bb.entries[0].constraints.is_empty());
    }

    #[test]
    fn parse_binding_unknown_constraint_errors() {
        let src = r#"
type Ping { n: Int; }
topic Evt { payload: Ping; }

main locus App {
    bindings {
        Evt: unix("/tmp/evt.sock") where banana;
    }
}
"#;
        let err = parse_str(src).expect_err("expected parse error");
        assert!(
            err.iter()
                .any(|d| d.message.contains("unknown binding constraint")),
            "expected unknown-constraint diag, got: {:?}",
            err
        );
    }

    #[test]
    fn parse_binding_where_works_on_adapter_transport() {
        // `where` clause sits after the transport regardless of
        // which variant — unix or adapter.
        let src = r#"
type Ping { n: Int; }
topic Evt { payload: Ping; }

main locus App {
    bindings {
        Evt: MyAdapter { url: "nats://x" } where cross_machine;
    }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let locus = prog
            .items
            .iter()
            .find_map(|it| match it {
                TopDecl::Locus(l) if l.is_main => Some(l),
                _ => None,
            })
            .expect("main locus");
        let bb = locus
            .members
            .iter()
            .find_map(|m| match m {
                LocusMember::Bindings(b) => Some(b),
                _ => None,
            })
            .expect("bindings block");
        let cs: Vec<BindingConstraint> = bb.entries[0]
            .constraints
            .iter()
            .map(|sc| sc.kind)
            .collect();
        assert_eq!(cs, vec![BindingConstraint::CrossMachine]);
    }

    #[test]
    fn parse_binding_adapter_and_codec_through_an_import_alias() {
        // GH #1034: a library ships its adapter and codec, and the
        // importer names both through the alias. Each keeps the
        // joined-path `Ident` shape a qualified topic has (#527 B6).
        let src = r#"
import "../nats" as nats;
main locus App {
    bindings {
        nats::Evt: nats::NatsAdapter { url: "nats://x" } codec(nats::Json { }) where cross_machine;
    }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let bb = prog
            .items
            .iter()
            .find_map(|it| match it {
                TopDecl::Locus(l) if l.is_main => l.members.iter().find_map(|m| match m {
                    LocusMember::Bindings(b) => Some(b),
                    _ => None,
                }),
                _ => None,
            })
            .expect("bindings block");
        let entry = &bb.entries[0];
        assert_eq!(entry.topic.name, "nats::Evt");
        match &entry.transport {
            TransportSpec::Adapter { locus, inits, .. } => {
                assert_eq!(locus.name, "nats::NatsAdapter");
                assert_eq!(inits.len(), 1);
            }
            other => panic!("expected an adapter transport, got {other:?}"),
        }
        assert_eq!(entry.codec.as_ref().expect("codec").locus.name, "nats::Json");
        assert_eq!(entry.constraints.len(), 1);
    }

    #[test]
    fn parse_binding_lowercase_qualified_head_is_not_an_adapter() {
        // The case rule reads the LAST segment: `nats::connect(...)`
        // is neither an adapter literal nor a transport constructor.
        let src = r#"
main locus App {
    bindings { Evt: nats::connect { }; }
}
"#;
        let err = parse_str(src).expect_err("expected parse error");
        assert!(
            err.iter().any(|d| d.message.contains("unknown transport constructor `nats::connect`")),
            "got: {:?}",
            err
        );
    }

    #[test]
    fn parse_shm_ring_transport_with_default_slot_count() {
        // Form K4b + K7 (2026-05-20): `shm_ring("/name", on_overflow: X)`
        // parses; slot_count defaults to 128; on_overflow is
        // required.
        let src = r#"
type Ping { n: Int; }
topic Evt { payload: Ping; }

main locus App {
    bindings {
        Evt: shm_ring("/hale_evt", on_overflow: drop) where zero_copy;
    }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let locus = prog
            .items
            .iter()
            .find_map(|it| match it {
                TopDecl::Locus(l) if l.is_main => Some(l),
                _ => None,
            })
            .expect("main locus");
        let bb = locus
            .members
            .iter()
            .find_map(|m| match m {
                LocusMember::Bindings(b) => Some(b),
                _ => None,
            })
            .expect("bindings block");
        assert_eq!(bb.entries.len(), 1);
        match &bb.entries[0].transport {
            TransportSpec::ShmRing { name, slot_count, overflow, .. } => {
                assert_eq!(name, "/hale_evt");
                assert_eq!(*slot_count, 128);
                assert_eq!(*overflow, ShmRingOverflow::Drop);
            }
            other => panic!("expected ShmRing, got {:?}", other),
        }
    }

    #[test]
    fn parse_shm_ring_with_explicit_slot_count() {
        let src = r#"
type Ping { n: Int; }
topic Evt { payload: Ping; }

main locus App {
    bindings {
        Evt: shm_ring("/hale_evt", slot_count: 256, on_overflow: block);
    }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let locus = prog
            .items
            .iter()
            .find_map(|it| match it {
                TopDecl::Locus(l) if l.is_main => Some(l),
                _ => None,
            })
            .expect("main locus");
        let bb = locus
            .members
            .iter()
            .find_map(|m| match m {
                LocusMember::Bindings(b) => Some(b),
                _ => None,
            })
            .expect("bindings block");
        match &bb.entries[0].transport {
            TransportSpec::ShmRing { name, slot_count, overflow, .. } => {
                assert_eq!(name, "/hale_evt");
                assert_eq!(*slot_count, 256);
                assert_eq!(*overflow, ShmRingOverflow::Block);
            }
            other => panic!("expected ShmRing, got {:?}", other),
        }
    }

    #[test]
    fn parse_shm_ring_zero_slot_count_rejected() {
        let src = r#"
type Ping { n: Int; }
topic Evt { payload: Ping; }

main locus App {
    bindings {
        Evt: shm_ring("/hale_evt", slot_count: 0, on_overflow: drop);
    }
}
"#;
        let err = parse_str(src).expect_err("expected error");
        assert!(
            err.iter()
                .any(|d| d.message.contains("slot_count must be positive")),
            "expected positive-slot-count diag, got: {:?}",
            err
        );
    }

    #[test]
    fn parse_shm_ring_missing_on_overflow_rejected() {
        // Form K7: on_overflow is REQUIRED — no default. Forces
        // the user to think about back-pressure semantics.
        let src = r#"
type Ping { n: Int; }
topic Evt { payload: Ping; }

main locus App {
    bindings {
        Evt: shm_ring("/hale_evt", slot_count: 64) where zero_copy;
    }
}
"#;
        let err = parse_str(src).expect_err("expected error");
        assert!(
            err.iter()
                .any(|d| d.message.contains("requires `on_overflow:`")),
            "expected missing-on_overflow diag, got: {:?}",
            err
        );
    }

    #[test]
    fn parse_shm_ring_unknown_overflow_policy_rejected() {
        let src = r#"
type Ping { n: Int; }
topic Evt { payload: Ping; }

main locus App {
    bindings {
        Evt: shm_ring("/hale_evt", on_overflow: ignore);
    }
}
"#;
        let err = parse_str(src).expect_err("expected error");
        assert!(
            err.iter()
                .any(|d| d.message.contains("unknown `on_overflow` policy")),
            "expected unknown-policy diag, got: {:?}",
            err
        );
    }

    #[test]
    fn parse_shm_ring_overflow_fail_policy() {
        let src = r#"
type Ping { n: Int; }
topic Evt { payload: Ping; }

main locus App {
    bindings {
        Evt: shm_ring("/hale_evt", on_overflow: fail);
    }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let locus = prog
            .items
            .iter()
            .find_map(|it| match it {
                TopDecl::Locus(l) if l.is_main => Some(l),
                _ => None,
            })
            .expect("main locus");
        let bb = locus
            .members
            .iter()
            .find_map(|m| match m {
                LocusMember::Bindings(b) => Some(b),
                _ => None,
            })
            .expect("bindings block");
        match &bb.entries[0].transport {
            TransportSpec::ShmRing { overflow, .. } => {
                assert_eq!(*overflow, ShmRingOverflow::Fail);
            }
            other => panic!("expected ShmRing, got {:?}", other),
        }
    }

    #[test]
    fn parse_array_literal_with_trailing_comma() {
        // v1.x polish (2026-05-20): multi-line array literals
        // with trailing commas now parse. Single-line form
        // works too — same code path. Reported as a cosmetic
        // friction by a downstream consumer; idiomatic Hale
        // mirrors Rust's trailing-comma allowance on collection
        // literals.
        let multi_line = r#"
            type B { v: Int; }
            fn main() {
                let xs = [
                    B { v: 1 },
                    B { v: 2 },
                ];
            }
        "#;
        parse_str(multi_line).expect("multi-line array literal");

        let single_line_trailing = r#"
            type B { v: Int; }
            fn main() {
                let xs = [B { v: 1 }, B { v: 2 },];
            }
        "#;
        parse_str(single_line_trailing).expect("single-line trailing comma");

        // No-trailing-comma stays admissible (was the only
        // shape that worked pre-fix).
        let no_trailing = r#"
            type B { v: Int; }
            fn main() {
                let xs = [B { v: 1 }, B { v: 2 }];
            }
        "#;
        parse_str(no_trailing).expect("no trailing comma");
    }

    #[test]
    fn parse_shm_ring_unknown_kwarg_rejected() {
        let src = r#"
type Ping { n: Int; }
topic Evt { payload: Ping; }

main locus App {
    bindings {
        Evt: shm_ring("/hale_evt", slot_size: 80);
    }
}
"#;
        let err = parse_str(src).expect_err("expected error");
        assert!(
            err.iter()
                .any(|d| d.message.contains("unknown") && d.message.contains("shm_ring")),
            "expected unknown-kwarg diag, got: {:?}",
            err
        );
    }

    #[test]
    fn parse_adapter_binding_transport() {
        // Wave B: a capitalized head followed by `{ ... }` parses
        // as TransportSpec::Adapter with the field inits captured.
        let src = r#"
type Ping { n: Int; }
topic Evt { payload: Ping; }

main locus App {
    bindings {
        Evt: MyAdapter { url: "nats://localhost", retries: 3 };
    }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let locus = prog
            .items
            .iter()
            .find_map(|it| match it {
                TopDecl::Locus(l) if l.is_main => Some(l),
                _ => None,
            })
            .expect("main locus");
        let bb = locus
            .members
            .iter()
            .find_map(|m| match m {
                LocusMember::Bindings(b) => Some(b),
                _ => None,
            })
            .expect("bindings block");
        assert_eq!(bb.entries.len(), 1);
        let entry = &bb.entries[0];
        assert_eq!(entry.topic.name, "Evt");
        match &entry.transport {
            TransportSpec::Adapter { locus, inits, .. } => {
                assert_eq!(locus.name, "MyAdapter");
                assert_eq!(inits.len(), 2);
                assert_eq!(inits[0].name.name, "url");
                assert_eq!(inits[1].name.name, "retries");
            }
            other => panic!("expected Adapter transport, got {:?}", other),
        }
    }

    // F.31 (2026-05-23): placement block parser tests.

    fn placement_block_of(prog: &Program) -> &PlacementBlock {
        let locus = prog
            .items
            .iter()
            .find_map(|it| match it {
                TopDecl::Locus(l) if l.is_main => Some(l),
                _ => None,
            })
            .expect("main locus");
        locus
            .members
            .iter()
            .find_map(|m| match m {
                LocusMember::Placement(p) => Some(p),
                _ => None,
            })
            .expect("placement block")
    }

    #[test]
    fn parse_placement_pinned_bare() {
        let src = r#"
locus Job { run() { } }

main locus App {
    params { job: Job = Job { }; }
    placement { job: pinned; }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let pb = placement_block_of(&prog);
        assert_eq!(pb.entries.len(), 1);
        assert_eq!(pb.entries[0].field.name, "job");
        match &pb.entries[0].spec {
            PlacementSpec::Pinned { affinity: PinAffinity::Any, .. } => {}
            other => panic!("expected Pinned{{ affinity: Any }}, got {:?}", other),
        }
    }

    #[test]
    fn parse_placement_pinned_with_core() {
        let src = r#"
locus Worker { run() { } }

main locus App {
    params { w: Worker = Worker { }; }
    placement { w: pinned(core = 3); }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let pb = placement_block_of(&prog);
        match &pb.entries[0].spec {
            PlacementSpec::Pinned {
                affinity: PinAffinity::Cores(CoreSpec::Single(3)),
                ..
            } => {}
            other => panic!(
                "expected Pinned{{ affinity: Cores(Single(3)) }}, got {:?}",
                other
            ),
        }
    }

    #[test]
    fn parse_placement_pinned_cores_range_exclusive() {
        let src = r#"
locus Worker { run() { } }

main locus App {
    params { w: Worker = Worker { }; }
    placement { w: pinned(cores = 4..12); }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let pb = placement_block_of(&prog);
        match &pb.entries[0].spec {
            PlacementSpec::Pinned {
                affinity:
                    PinAffinity::Cores(CoreSpec::Range { lo: 4, hi: 12, inclusive: false }),
                ..
            } => {}
            other => panic!(
                "expected Pinned cores 4..12 (exclusive), got {:?}",
                other
            ),
        }
    }

    #[test]
    fn parse_placement_pinned_cores_range_inclusive() {
        let src = r#"
locus Worker { run() { } }

main locus App {
    params { w: Worker = Worker { }; }
    placement { w: pinned(cores = 4..=11); }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let pb = placement_block_of(&prog);
        match &pb.entries[0].spec {
            PlacementSpec::Pinned {
                affinity:
                    PinAffinity::Cores(CoreSpec::Range { lo: 4, hi: 11, inclusive: true }),
                ..
            } => {}
            other => panic!(
                "expected Pinned cores 4..=11 (inclusive), got {:?}",
                other
            ),
        }
    }

    #[test]
    fn parse_placement_pinned_cores_set() {
        // Trailing comma allowed, order preserved in the AST
        // (dedup/sort happens at expand()).
        let src = r#"
locus Worker { run() { } }

main locus App {
    params { w: Worker = Worker { }; }
    placement { w: pinned(cores = {5, 1, 9,}); }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let pb = placement_block_of(&prog);
        match &pb.entries[0].spec {
            PlacementSpec::Pinned {
                affinity: PinAffinity::Cores(CoreSpec::Set(v)),
                ..
            } => {
                assert_eq!(v, &[5, 1, 9]);
            }
            other => panic!("expected Pinned cores set, got {:?}", other),
        }
    }

    #[test]
    fn parse_placement_pinned_cores_single_int_rejected() {
        // `cores = 5` (no range/set) should point at `core = N`.
        let src = r#"
locus Worker { run() { } }

main locus App {
    params { w: Worker = Worker { }; }
    placement { w: pinned(cores = 5); }
}
"#;
        let err = parse_str(src).expect_err("should reject");
        let msg = format!("{:?}", err);
        assert!(
            msg.contains("pinned(core = N)"),
            "expected hint toward `pinned(core = N)`; got: {}",
            msg
        );
    }

    #[test]
    fn parse_placement_pinned_unknown_attr_mentions_cores() {
        let src = r#"
locus Worker { run() { } }

main locus App {
    params { w: Worker = Worker { }; }
    placement { w: pinned(cpu = 5); }
}
"#;
        let err = parse_str(src).expect_err("should reject");
        let msg = format!("{:?}", err);
        assert!(
            msg.contains("core") && msg.contains("cores"),
            "expected diagnostic naming `core` and `cores`; got: {}",
            msg
        );
    }

    #[test]
    fn parse_placement_pinned_cores_expand_semantics() {
        // The static expansion the typechecker + codegen share:
        // exclusive drops hi, inclusive keeps it, sets are
        // sorted + deduped.
        assert_eq!(
            CoreSpec::Range { lo: 4, hi: 12, inclusive: false }.expand(),
            (4..=11).collect::<Vec<i64>>()
        );
        assert_eq!(
            CoreSpec::Range { lo: 4, hi: 11, inclusive: true }.expand(),
            (4..=11).collect::<Vec<i64>>()
        );
        assert_eq!(
            CoreSpec::Range { lo: 4, hi: 4, inclusive: false }.expand(),
            Vec::<i64>::new()
        );
        assert_eq!(
            CoreSpec::Set(vec![9, 1, 5, 1]).expand(),
            vec![1, 5, 9]
        );
        assert_eq!(CoreSpec::Single(7).expand(), vec![7]);
    }

    // === Topology Phase 1b: topology { } + pinned(node=/l3=) ===

    fn topology_block_of(prog: &Program) -> &TopologyBlock {
        let locus = prog
            .items
            .iter()
            .find_map(|it| match it {
                TopDecl::Locus(l) if l.is_main => Some(l),
                _ => None,
            })
            .expect("main locus");
        locus
            .members
            .iter()
            .find_map(|m| match m {
                LocusMember::Topology(t) => Some(t),
                _ => None,
            })
            .expect("topology block")
    }

    #[test]
    fn parse_topology_block_full() {
        let src = r#"
locus W { run() { } }

main locus App {
    topology {
        reserve cores 0..2;
        node 0 {
            l3 fast { cores 4..8; }
            l3 slow { cores 8..12; }
        }
        node 1 {
            l3 heavy { cores 12..16; }
        }
    }
    params { w: W = W { }; }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let tb = topology_block_of(&prog);
        // one reserve spec
        assert_eq!(tb.reserved.len(), 1);
        assert_eq!(tb.reserved_cores(), vec![0, 1]);
        // two nodes
        assert_eq!(tb.nodes.len(), 2);
        assert_eq!(tb.nodes[0].id, 0);
        assert_eq!(tb.nodes[1].id, 1);
        // node 0 has two domains; node cores are the union
        assert_eq!(tb.nodes[0].domains.len(), 2);
        assert_eq!(
            tb.node_cores(0),
            Some((4..12).collect::<Vec<i64>>())
        );
        // l3 resolution by (globally unique) name
        assert_eq!(tb.l3_cores("fast"), Some((4..8).collect()));
        assert_eq!(tb.l3_cores("heavy"), Some((12..16).collect()));
        assert_eq!(tb.l3_cores("missing"), None);
        assert_eq!(tb.node_cores(9), None);
    }

    #[test]
    fn parse_pinned_node_affinity() {
        let src = r#"
locus W { run() { } }

main locus App {
    topology { node 0 { l3 fast { cores 4..8; } } }
    params { w: W = W { }; }
    placement { w: pinned(node = 0); }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let pb = placement_block_of(&prog);
        match &pb.entries[0].spec {
            PlacementSpec::Pinned { affinity: PinAffinity::Node(0), .. } => {}
            other => panic!("expected Pinned node 0, got {:?}", other),
        }
    }

    #[test]
    fn parse_pinned_l3_affinity() {
        let src = r#"
locus W { run() { } }

main locus App {
    topology { node 0 { l3 fast { cores 4..8; } } }
    params { w: W = W { }; }
    placement { w: pinned(l3 = fast); }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let pb = placement_block_of(&prog);
        match &pb.entries[0].spec {
            PlacementSpec::Pinned { affinity: PinAffinity::L3(name), .. } => {
                assert_eq!(name.name, "fast");
            }
            other => panic!("expected Pinned l3 fast, got {:?}", other),
        }
    }

    #[test]
    fn parse_topology_outside_main_rejected() {
        let src = r#"
locus NotMain {
    topology { node 0 { l3 x { cores 1..3; } } }
    run() { }
}
"#;
        let err = parse_str(src).expect_err("should reject");
        let msg = format!("{:?}", err);
        assert!(
            msg.contains("topology") && msg.contains("main"),
            "expected topology-is-main-only diagnostic; got: {}",
            msg
        );
    }

    #[test]
    fn parse_pinned_unknown_attr_mentions_node_l3() {
        let src = r#"
locus W { run() { } }

main locus App {
    params { w: W = W { }; }
    placement { w: pinned(socket = 0); }
}
"#;
        let err = parse_str(src).expect_err("should reject");
        let msg = format!("{:?}", err);
        assert!(
            msg.contains("node") && msg.contains("l3"),
            "expected diagnostic naming node and l3; got: {}",
            msg
        );
    }

    // === Topology Phase 1c: replicas ==============================

    #[test]
    fn parse_pinned_cores_and_replicas() {
        let src = r#"
locus W { run() { } }

main locus App {
    params { w: W = W { }; }
    placement { w: pinned(cores = 4..12, replicas = 8); }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let pb = placement_block_of(&prog);
        match &pb.entries[0].spec {
            PlacementSpec::Pinned {
                affinity:
                    PinAffinity::Cores(CoreSpec::Range { lo: 4, hi: 12, inclusive: false }),
                replicas: Some(8),
            } => {}
            other => panic!("expected pinned cores 4..12 replicas 8, got {:?}", other),
        }
    }

    #[test]
    fn parse_pinned_node_and_replicas() {
        // replicas composes with a topology domain target
        let src = r#"
locus W { run() { } }

main locus App {
    topology { node 0 { l3 fast { cores 4..8; } } }
    params { w: W = W { }; }
    placement { w: pinned(node = 0, replicas = 4); }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let pb = placement_block_of(&prog);
        match &pb.entries[0].spec {
            PlacementSpec::Pinned {
                affinity: PinAffinity::Node(0),
                replicas: Some(4),
            } => {}
            other => panic!("expected pinned node 0 replicas 4, got {:?}", other),
        }
    }

    #[test]
    fn parse_pinned_replicas_only() {
        // replicas with no affinity → Any, K OS-scheduled instances
        let src = r#"
locus W { run() { } }

main locus App {
    params { w: W = W { }; }
    placement { w: pinned(replicas = 3); }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let pb = placement_block_of(&prog);
        match &pb.entries[0].spec {
            PlacementSpec::Pinned {
                affinity: PinAffinity::Any,
                replicas: Some(3),
            } => {}
            other => panic!("expected pinned Any replicas 3, got {:?}", other),
        }
    }

    #[test]
    fn parse_pinned_bare_has_no_replicas() {
        let src = r#"
locus W { run() { } }

main locus App {
    params { w: W = W { }; }
    placement { w: pinned; }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let pb = placement_block_of(&prog);
        match &pb.entries[0].spec {
            PlacementSpec::Pinned {
                affinity: PinAffinity::Any,
                replicas: None,
            } => {}
            other => panic!("expected bare pinned, got {:?}", other),
        }
    }

    #[test]
    fn parse_pinned_double_affinity_rejected() {
        let src = r#"
locus W { run() { } }

main locus App {
    params { w: W = W { }; }
    placement { w: pinned(core = 1, cores = 2..4); }
}
"#;
        let err = parse_str(src).expect_err("should reject");
        let msg = format!("{:?}", err);
        assert!(
            msg.contains("already has an affinity"),
            "expected double-affinity diagnostic; got: {}",
            msg
        );
    }

    #[test]
    fn parse_cooperative_replicas_rejected() {
        let src = r#"
locus W { run() { } }

main locus App {
    params { w: W = W { }; }
    placement { w: cooperative(pool = io, replicas = 4); }
}
"#;
        let err = parse_str(src).expect_err("should reject");
        let msg = format!("{:?}", err);
        assert!(
            msg.contains("replicas") && msg.contains("pinned"),
            "expected 'replicas is pinned-only' diagnostic; got: {}",
            msg
        );
    }

    #[test]
    fn parse_placement_cooperative_bare() {
        let src = r#"
locus Worker { run() { } }

main locus App {
    params { w: Worker = Worker { }; }
    placement { w: cooperative; }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let pb = placement_block_of(&prog);
        match &pb.entries[0].spec {
            PlacementSpec::Cooperative { pool: None, .. } => {}
            other => panic!(
                "expected Cooperative{{ pool: None }}, got {:?}", other
            ),
        }
    }

    #[test]
    fn parse_placement_cooperative_with_pool() {
        let src = r#"
locus Worker { run() { } }

main locus App {
    params { w: Worker = Worker { }; }
    placement { w: cooperative(pool = io); }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let pb = placement_block_of(&prog);
        match &pb.entries[0].spec {
            PlacementSpec::Cooperative { pool: Some(p), .. } => {
                assert_eq!(p.name, "io");
            }
            other => panic!(
                "expected Cooperative{{ pool: Some(io) }}, got {:?}", other
            ),
        }
    }

    #[test]
    fn parse_placement_multiple_entries() {
        let src = r#"
locus A { run() { } }
locus B { run() { } }
locus C { run() { } }

main locus App {
    params {
        a: A = A { };
        b: B = B { };
        c: C = C { };
    }
    placement {
        a: pinned(core = 1);
        b: pinned(core = 2);
        c: cooperative(pool = io);
    }
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let pb = placement_block_of(&prog);
        assert_eq!(pb.entries.len(), 3);
        assert_eq!(pb.entries[0].field.name, "a");
        assert_eq!(pb.entries[1].field.name, "b");
        assert_eq!(pb.entries[2].field.name, "c");
    }

    #[test]
    fn parse_placement_outside_main_rejected() {
        let src = r#"
locus NotMain {
    placement { x: pinned; }
}
"#;
        let err = parse_str(src).expect_err("should reject");
        let msg = format!("{:?}", err);
        assert!(
            msg.contains("placement") && msg.contains("main"),
            "expected diagnostic about placement being main-only; got: {}",
            msg
        );
    }

    #[test]
    fn parse_old_schedule_annotation_rejected() {
        // F.31: `: schedule pinned` is no longer accepted on
        // a locus declaration. Diag should hint at the new
        // placement-block shape.
        let src = r#"
locus Old : schedule pinned {
    run() { }
}
"#;
        let err = parse_str(src).expect_err("should reject");
        let msg = format!("{:?}", err);
        assert!(
            msg.contains("placement") || msg.contains("F.31"),
            "expected diag to mention placement / F.31 migration; got: {}",
            msg
        );
    }

    // === FUv0.8.2 #7 target capability-block tests =========

    #[test]
    fn parse_target_decl_with_capabilities() {
        let src = r#"
target browser_js {
    arenas.epoch_view,
    time.monotonic,
    time.wallclock,
    random.csprng,
    gfx.canvas2d,
}
"#;
        let prog = parse_str(src).expect("parse failed");
        assert_eq!(prog.items.len(), 1);
        match &prog.items[0] {
            TopDecl::Target(t) => {
                assert_eq!(t.name.name, "browser_js");
                assert_eq!(t.capabilities.len(), 5);
                // First cap is `arenas.epoch_view` — 2 segments.
                assert_eq!(t.capabilities[0].segments.len(), 2);
                assert_eq!(t.capabilities[0].segments[0].name, "arenas");
                assert_eq!(t.capabilities[0].segments[1].name, "epoch_view");
                // Last cap is `gfx.canvas2d`.
                assert_eq!(t.capabilities[4].segments[0].name, "gfx");
                assert_eq!(t.capabilities[4].segments[1].name, "canvas2d");
            }
            other => panic!("expected Target decl, got: {:?}", other),
        }
    }

    #[test]
    fn parse_target_decl_with_no_capabilities() {
        // Empty body is legal — a target with no capabilities
        // is a target the program can only do pure computation
        // on (no I/O, no time, no anything). Useful for
        // sandbox-target builds.
        let src = "target empty { }";
        let prog = parse_str(src).expect("parse failed");
        match &prog.items[0] {
            TopDecl::Target(t) => {
                assert_eq!(t.name.name, "empty");
                assert!(t.capabilities.is_empty());
            }
            _ => panic!("expected Target"),
        }
    }

    #[test]
    fn parse_target_decl_trailing_comma_allowed() {
        let src = "target native { time.monotonic, io.fs, }";
        let prog = parse_str(src).expect("parse failed");
        match &prog.items[0] {
            TopDecl::Target(t) => {
                assert_eq!(t.capabilities.len(), 2);
            }
            _ => panic!("expected Target"),
        }
    }

    #[test]
    fn parse_target_decl_single_segment_capability() {
        // A bare identifier (no dot) is also a valid capability
        // — useful for top-level "the whole subsystem" gates
        // like `target wasm { wasi }`.
        let src = "target wasm { wasi, time.monotonic }";
        let prog = parse_str(src).expect("parse failed");
        match &prog.items[0] {
            TopDecl::Target(t) => {
                assert_eq!(t.capabilities[0].segments.len(), 1);
                assert_eq!(t.capabilities[0].segments[0].name, "wasi");
                assert_eq!(t.capabilities[1].segments.len(), 2);
            }
            _ => panic!("expected Target"),
        }
    }

    #[test]
    fn parse_target_decl_alongside_other_top_decls() {
        let src = r#"
target native { time.monotonic }
locus L { run() { } }
fn main() { L { }; }
"#;
        let prog = parse_str(src).expect("parse failed");
        assert_eq!(prog.items.len(), 3);
        assert!(matches!(prog.items[0], TopDecl::Target(_)));
        assert!(matches!(prog.items[1], TopDecl::Locus(_)));
        assert!(matches!(prog.items[2], TopDecl::Fn(_)));
    }

    // === Phase 3 routing-key tests (2026-05-25) ============

    #[test]
    fn parse_topic_with_keyed_by_and_on_unmatched() {
        let src = r#"
type L2Data { sym_id: Int; }
topic MarketL2 {
    payload: L2Data;
    subject: "venue.l2";
    keyed_by sym_id;
    on_unmatched: swallow;
}
"#;
        let prog = parse_str(src).expect("parse failed");
        let topic = prog.items.iter().find_map(|d| match d {
            TopDecl::Topic(t) => Some(t),
            _ => None,
        }).expect("topic decl");
        assert_eq!(topic.name.name, "MarketL2");
        assert_eq!(
            topic.keyed_by.as_ref().map(|i| i.name.as_str()),
            Some("sym_id")
        );
        assert_eq!(topic.on_unmatched, Some(UnmatchedPolicy::Swallow));
    }

    #[test]
    fn parse_topic_keyed_by_without_on_unmatched_defaults_none() {
        // `on_unmatched` absent → AST stores None; semantics
        // layer treats None as Swallow at lowering time.
        let src = r#"
type T { id: Int; }
topic K { payload: T; subject: "k"; keyed_by id; }
"#;
        let prog = parse_str(src).expect("parse");
        let topic = prog.items.iter().find_map(|d| match d {
            TopDecl::Topic(t) => Some(t),
            _ => None,
        }).expect("topic");
        assert_eq!(topic.keyed_by.as_ref().unwrap().name, "id");
        assert!(topic.on_unmatched.is_none());
    }

    #[test]
    fn parse_topic_on_unmatched_fail_and_fallback() {
        let src = r#"
type T { id: Int; }
topic A { payload: T; subject: "a"; keyed_by id; on_unmatched: fail; }
topic B { payload: T; subject: "b"; keyed_by id; on_unmatched: fallback; }
"#;
        let prog = parse_str(src).expect("parse");
        let topics: Vec<_> = prog
            .items
            .iter()
            .filter_map(|d| match d {
                TopDecl::Topic(t) => Some(t),
                _ => None,
            })
            .collect();
        assert_eq!(topics.len(), 2);
        assert_eq!(topics[0].on_unmatched, Some(UnmatchedPolicy::Fail));
        assert_eq!(topics[1].on_unmatched, Some(UnmatchedPolicy::Fallback));
    }

    #[test]
    fn parse_topic_on_unmatched_unknown_policy_rejected() {
        let src = r#"
type T { id: Int; }
topic K { payload: T; subject: "k"; keyed_by id; on_unmatched: yolo; }
"#;
        let err = parse_str(src).err().expect("expected parse error");
        let msg = format!("{:?}", err);
        assert!(
            msg.contains("yolo") || msg.contains("on_unmatched"),
            "expected unknown-policy diag, got: {}",
            msg
        );
    }

    #[test]
    fn parse_subscribe_with_where_key_self_field() {
        let src = r#"
type T { id: Int; }
topic K { payload: T; subject: "k"; keyed_by id; }
locus Sub {
    params { my_id: Int = 0; }
    bus {
        subscribe K as on_k where key == self.my_id;
    }
    fn on_k(t: T) { }
}
fn main() { Sub { my_id: 1 }; }
"#;
        let prog = parse_str(src).expect("parse");
        let sub_locus = prog.items.iter().find_map(|d| match d {
            TopDecl::Locus(l) if l.name.name == "Sub" => Some(l),
            _ => None,
        }).expect("locus Sub");
        let bus = sub_locus.members.iter().find_map(|m| match m {
            LocusMember::Bus(b) => Some(b),
            _ => None,
        }).expect("bus block");
        let sub = bus.members.iter().find_map(|m| match m {
            BusMember::Subscribe { key_filter, .. } => Some(key_filter),
            _ => None,
        }).expect("subscribe");
        match sub.as_ref().expect("key_filter") {
            KeyFilter::Specific { .. } => { /* ok */ }
            other => panic!("expected Specific, got {:?}", other),
        }
    }

    #[test]
    fn parse_subscribe_with_where_key_underscore_sentinel() {
        let src = r#"
type T { id: Int; }
topic K { payload: T; subject: "k"; keyed_by id; on_unmatched: fallback; }
locus CatchAll {
    bus { subscribe K as on_unknown where key == _; }
    fn on_unknown(t: T) { }
}
fn main() { CatchAll { }; }
"#;
        let prog = parse_str(src).expect("parse");
        let locus = prog.items.iter().find_map(|d| match d {
            TopDecl::Locus(l) if l.name.name == "CatchAll" => Some(l),
            _ => None,
        }).expect("CatchAll");
        let bus = locus.members.iter().find_map(|m| match m {
            LocusMember::Bus(b) => Some(b),
            _ => None,
        }).unwrap();
        let sub_kf = bus.members.iter().find_map(|m| match m {
            BusMember::Subscribe { key_filter, .. } => Some(key_filter.clone()),
            _ => None,
        }).unwrap();
        assert!(matches!(
            sub_kf.as_ref().unwrap(),
            KeyFilter::Unmatched { .. }
        ));
    }

    #[test]
    fn parse_subscribe_without_key_filter_stays_none() {
        // Backward-compat: subscribe without `where key ==`
        // stores key_filter = None. Pre-existing programs are
        // unaffected.
        let src = r#"
type T { n: Int; }
topic K { payload: T; subject: "k"; }
locus L {
    bus { subscribe K as on_k; }
    fn on_k(t: T) { }
}
fn main() { L { }; }
"#;
        let prog = parse_str(src).expect("parse");
        let locus = prog.items.iter().find_map(|d| match d {
            TopDecl::Locus(l) if l.name.name == "L" => Some(l),
            _ => None,
        }).unwrap();
        let bus = locus.members.iter().find_map(|m| match m {
            LocusMember::Bus(b) => Some(b),
            _ => None,
        }).unwrap();
        let kf = bus.members.iter().find_map(|m| match m {
            BusMember::Subscribe { key_filter, .. } => Some(key_filter.clone()),
            _ => None,
        }).unwrap();
        assert!(kf.is_none());
    }

    // === F.55: perspectives were removed ==

    /// Each form a perspective program wrote is refused at the word
    /// that opened it, naming what replaces it.
    #[test]
    fn a_removed_perspective_form_is_refused_where_it_is_written() {
        for (src, word, shown) in [
            ("perspective Router { fn route(c: Int) -> Int; }\nfn main() { }\n", "perspective", "`perspective`"),
            ("locus V1 : serves Router { }\nfn main() { }\n", "serves", "`serves`"),
            ("locus G { params { r: perspective(Router); } }\nfn main() { }\n", "perspective", "`perspective(P)`"),
            ("locus G { fn swap() { reperspective self.r as V2; } }\nfn main() { }\n", "reperspective", "`reperspective`"),
        ] {
            let errs = parse_str(src).expect_err(src);
            let e = &errs[0];
            assert_eq!(&src[e.span.start.as_usize()..e.span.start.as_usize() + word.len()], word, "{src}: {e:?}");
            assert!(e.message.starts_with(&format!("{shown}: perspectives were removed")), "{}", e.message);
            assert!(e.message.contains("F.55") && e.message.contains("`interface`"), "{}", e.message);
            assert!(e.message.contains("`reperspective` has no replacement"), "{}", e.message);
        }
    }

    /// The five words are names again: a binding, a field, a param, a fn.
    #[test]
    fn the_removed_perspective_words_are_names() {
        for w in ["perspective", "reperspective", "serves", "serialize_as", "stable_when"] {
            let src = format!(
                "type R {{ {w}: Int; }}\n\
                 fn {w}(x: Int) -> Int {{ return x; }}\n\
                 fn main() {{ let {w} = R {{ {w}: 1 }}; println({w}.{w}); }}\n"
            );
            parse_str(&src).unwrap_or_else(|e| panic!("`{w}` as a name: {e:?}"));
            assert!(!crate::keywords::all().contains(&w), "`{w}` is no keyword");
        }
    }
}

/// Parse one complete proposition for the canonical theorem reader.
pub fn proof_proposition(source: &str) -> Option<ClaimProposition> {
    let mut parser = Parser::new(crate::lex(source).ok()?);
    let p = parser.parse_proposition(64).ok()?;
    (parser.diags.is_empty() && matches!(parser.peek(), TokenKind::Eof)).then_some(p)
}

/// Parse one complete expression for the canonical proof-operand reader.
/// Trailing tokens and recovered parses are invalid on the wire.
pub fn proof_expression(source: &str) -> Option<Expr> {
    let mut parser = Parser::new(crate::lex(source).ok()?);
    let expr = parser.parse_expr().ok()?;
    (parser.diags.is_empty() && matches!(parser.peek(), TokenKind::Eof)).then_some(expr)
}
