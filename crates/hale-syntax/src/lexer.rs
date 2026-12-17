//! Lexer for Hale source.
//!
//! Produces a stream of [`Token`] values from a source string per
//! `spec/tokens.md`. Hand-written; zero external dependencies.

use crate::error::Diag;
use crate::span::Span;

/// A token produced by the lexer.
#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

impl Token {
    pub fn new(kind: TokenKind, span: Span) -> Self {
        Token { kind, span }
    }
}

/// v1.x-10: one segment of an f-string body. The lexer splits an
/// `f"..."` literal into a sequence of these so the parser doesn't
/// have to rescan for `{...}` boundaries (and `{{` / `}}` escapes
/// are already resolved into the Lit variant).
#[derive(Debug, Clone, PartialEq)]
pub enum FStringPart {
    /// Literal text fragment (escape-processed; braces unescaped).
    Lit(String),
    /// Raw text between `{` and `}`. Parsed as an Hale expression
    /// at parse time; an empty Interp is a lex error.
    ///
    /// `start`/`end` are the body's byte offsets in the ORIGINAL
    /// source, so the parser can shift the sub-parse's spans back
    /// into the enclosing file. Without them every diagnostic about
    /// an interpolation pointed at offset 0 of a string that only
    /// exists inside the lexer — GH #469's A4: `f"{point}"` reported
    /// its type error at `1:1`, on whatever happened to be the first
    /// declaration in the file.
    ///
    /// The mapping is exact when the body has no escapes and
    /// approximate when it does (`\"` is two source bytes and one
    /// body byte). `end` bounds that drift: a shifted span is
    /// clamped into `start..=end`, so the worst case is a caret
    /// somewhere inside the right `{...}` rather than a caret in the
    /// wrong construct.
    Interp {
        body: String,
        start: usize,
        end: usize,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    // Identifiers and literals
    Ident(String),
    IntLit(i64),
    /// GH #2121: a decimal integer literal past `Int`'s max, 2^63
    /// through 2^64 - 1: a `U64` (`Literal::U64`). A radix literal keeps
    /// its bit pattern in an `IntLit`, as it always has.
    U64Lit(u64),
    FloatLit(f64),
    /// Decimal literal carries the raw text (without the `d` suffix).
    DecimalLit(String),
    /// String literal payload (already escape-processed).
    StringLit(String),
    /// v1.x-10 f-string: pre-split sequence of literal text + raw
    /// interpolation-body parts. The parser sub-parses each Interp
    /// part as a small expression and desugars the whole token to
    /// `Lit + to_string(expr) + Lit + ...` joined by `+`.
    FStringLit(Vec<FStringPart>),
    /// Bytes literal payload.
    BytesLit(Vec<u8>),
    /// GH #1076: a quantity literal, a decimal integer immediately
    /// followed by a name (`500ms`, `3bp`, `1_250_000USD`): the
    /// magnitude and the unit's name as written. Which unit the name is
    /// (the stdlib's time catalogue's `ms`, a program's `bp`) is the
    /// catalogue's to say, not the lexer's (U4).
    QuantityLit(u64, String),
    /// Time literal carries the raw ISO-8601 text (without backticks).
    TimeLit(String),

    // Keywords — declaration
    Locus,
    Type,
    Const,
    Fn,
    Import,

    // GH friction sweep 2026-10-12 ("can't the compiler be smart
    // about context?"): the locus-member, lifecycle, mode, projection,
    // closure, recovery, contract, bus and placement-tier words are
    // CONTEXTUAL. They lex as `Ident` and the parser recognizes each in
    // the one position where it introduces syntax (`run() { }` at
    // locus-member position, `restart(c);` at statement head, `capacity { }`, `epoch tick;` inside a closure body, ...), so a
    // field, parameter, local, enum variant or fn may be named `run`,
    // `epoch`, `restart` or `capacity`. `keywords::CONTEXTUAL_KEYWORDS`
    // lists them; spec/tokens.md § Reserved words says where each one
    // is a keyword.

    // Keywords — statement / expression
    Let,
    Mut,
    If,
    Else,
    Match,
    For,
    In,
    While,
    Return,
    Break,
    Continue,
    True,
    False,
    Nil,
    KwSelf,
    Interface,

    // (Primitive type names are not keywords. They are predefined
    // identifiers — `Int`, `U64`, `Float`, `Decimal`, `String`,
    // `Bool`, `Time`, `Duration`, `Bytes` — recognized in type
    // position by the parser. Lowercase forms have no language
    // meaning and may be used as ordinary identifiers / namespaces
    // (e.g. `time::sleep`).)

    // F.47: `trait`, `impl`, `async`, `await` and `macro` were reserved
    // for future use and are ordinary identifiers now, as `export` is
    // (`@export` is an annotation name, read after `@` like `@form`).
    // A feature that ever takes one of them takes it as a contextual
    // keyword (F.43).
    // v1.x-VIOLATE (F.27): `with` is no longer reserved at the
    // lexer level. The lexer emits it as an Ident; the parser
    // recognizes it contextually inside `violate_stmt`.

    // Operators / punctuation
    Plus,       // +
    Minus,      // -
    Star,       // *
    Slash,      // /
    Percent,    // %
    Eq,         // =
    EqEq,       // ==
    NotEq,      // !=
    Lt,         // <
    Gt,         // >
    LtEq,       // <=
    GtEq,       // >=
    AndAnd,     // &&
    OrOr,       // ||
    Bang,       // !
    Amp,        // &
    Pipe,       // |
    Caret,      // ^
    Tilde,      // ~
    Shl,        // <<
    Shr,        // >>
    LeftArrow,  // <-  (bus send: `"subject" <- msg`)
    PlusEq,     // +=
    MinusEq,    // -=
    StarEq,     // *=
    SlashEq,    // /=
    PercentEq,  // %=
    AmpEq,      // &=
    PipeEq,     // |=
    CaretEq,    // ^=
    TildeTilde, // ~~  (closure approx)
    Arrow,      // ->
    FatArrow,   // =>
    ColonColon, // ::
    DotDot,     // ..  (range; reserved)
    DotDotEq,   // ..= (range; reserved)
    Question,   // ?  (reserved)
    QuestionQuestion, // ?? (reserved)
    Colon,      // :
    Semi,       // ;
    Comma,      // ,
    Dot,        // .
    LBrace,     // {
    RBrace,     // }
    LParen,     // (
    RParen,     // )
    LBracket,   // [
    RBracket,   // ]
    At,         // @  (reserved)
    Hash,       // #  (reserved)
    Dollar,     // $  (reserved)

    /// End-of-file. Always the last token.
    Eof,
}

impl TokenKind {
    /// The source lexeme for a reserved-keyword token (`Some("locus")`
    /// for [`TokenKind::Locus`]), or `None` for any token that isn't a
    /// keyword. The reverse of the keyword match in
    /// `lex_ident_or_keyword`; `tests/keyword_sync.rs` keeps the two in
    /// sync via `keywords::HARD_KEYWORDS`.
    pub fn keyword_lexeme(&self) -> Option<&'static str> {
        Some(match self {
            TokenKind::Locus => "locus",
            TokenKind::Type => "type",
            TokenKind::Const => "const",
            TokenKind::Fn => "fn",
            TokenKind::Import => "import",
            TokenKind::Let => "let",
            TokenKind::Mut => "mut",
            TokenKind::If => "if",
            TokenKind::Else => "else",
            TokenKind::Match => "match",
            TokenKind::For => "for",
            TokenKind::In => "in",
            TokenKind::While => "while",
            TokenKind::Return => "return",
            TokenKind::Break => "break",
            TokenKind::Continue => "continue",
            TokenKind::True => "true",
            TokenKind::False => "false",
            TokenKind::Nil => "nil",
            TokenKind::KwSelf => "self",
            TokenKind::Interface => "interface",
            _ => return None,
        })
    }
}

/// Lex a source string into tokens. Returns either a token stream
/// (with [`TokenKind::Eof`] appended) or one or more diagnostics.
pub fn lex(source: &str) -> Result<Vec<Token>, Vec<Diag>> {
    let mut lx = Lexer::new(source);
    let mut tokens = Vec::new();
    let mut diags = Vec::new();
    loop {
        match lx.next_token() {
            Ok(Some(tok)) => {
                let is_eof = matches!(tok.kind, TokenKind::Eof);
                tokens.push(tok);
                if is_eof {
                    break;
                }
            }
            Ok(None) => continue, // skipped (whitespace / comment)
            Err(d) => {
                diags.push(d);
                lx.skip_one(); // recover by advancing past the bad byte
            }
        }
    }
    if diags.is_empty() {
        Ok(tokens)
    } else {
        Err(diags)
    }
}

struct Lexer<'a> {
    source: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Lexer<'a> {
    fn new(source: &'a str) -> Self {
        Lexer {
            source,
            bytes: source.as_bytes(),
            pos: 0,
        }
    }

    fn at_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_at(&self, n: usize) -> Option<u8> {
        self.bytes.get(self.pos + n).copied()
    }

    #[allow(dead_code)]
    fn bump(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn skip_one(&mut self) {
        if !self.at_eof() {
            self.pos += 1;
        }
    }

    fn skip_ws_and_comments(&mut self) {
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\r' | b'\n') => self.pos += 1,
                Some(b'/') if self.peek_at(1) == Some(b'/') => {
                    while let Some(b) = self.peek() {
                        if b == b'\n' {
                            break;
                        }
                        // spec/tokens.md permits non-ASCII inside
                        // comments. A bare `pos += 1` lands in the
                        // middle of a multi-byte UTF-8 sequence on
                        // chars like em-dash (—) or box-draw (─),
                        // which then trips the downstream
                        // `&source[..]` slice on a char-boundary
                        // check (brained FRICTION F.8). Advance by
                        // UTF-8 char width when the leading byte
                        // is non-ASCII.
                        if b < 0x80 {
                            self.pos += 1;
                        } else {
                            let ch = self.source[self.pos..]
                                .chars()
                                .next()
                                .expect("non-ASCII leading byte implies a char");
                            self.pos += ch.len_utf8();
                        }
                    }
                }
                Some(b'/') if self.peek_at(1) == Some(b'*') => {
                    self.pos += 2;
                    while let Some(b) = self.peek() {
                        if b == b'*' && self.peek_at(1) == Some(b'/') {
                            self.pos += 2;
                            break;
                        }
                        if b < 0x80 {
                            self.pos += 1;
                        } else {
                            let ch = self.source[self.pos..]
                                .chars()
                                .next()
                                .expect("non-ASCII leading byte implies a char");
                            self.pos += ch.len_utf8();
                        }
                    }
                }
                _ => return,
            }
        }
    }

    fn next_token(&mut self) -> Result<Option<Token>, Diag> {
        self.skip_ws_and_comments();
        if self.at_eof() {
            let span = Span::new(self.pos, self.pos);
            return Ok(Some(Token::new(TokenKind::Eof, span)));
        }

        let start = self.pos;
        let b = self.peek().unwrap();

        // v1.x-10 f-string literal: `f"..."`. Must precede the
        // generic ident path so the lone `f` doesn't lex as an
        // identifier when followed by an opening quote.
        if b == b'f' && self.source.as_bytes().get(self.pos + 1) == Some(&b'"') {
            self.pos += 1; // consume the leading `f`
            return self.lex_fstring(start).map(Some);
        }

        // B2 / G5: bytes literal `b"..."`. Same body as a string
        // literal, but escapes pass through as raw bytes (no UTF-
        // 8 promotion) so `\xNN` accepts the full 0x00..0xFF range.
        // Must precede the generic ident path so a lone `b`
        // followed by `"` doesn't lex as an identifier.
        if b == b'b' && self.source.as_bytes().get(self.pos + 1) == Some(&b'"') {
            self.pos += 1; // consume the leading `b`
            return self.lex_bytes(start).map(Some);
        }

        // GH #1995 S6: byte literal `b'/'`, one byte as an `Int`. It
        // lexes to an `IntLit` (its span keeps the spelling, which is
        // what `hale fmt` writes back), so it is an Int literal wherever
        // one is legal: an operand, an arm's pattern, a constant, an
        // array element. `'` was no token, so no program changes meaning.
        if b == b'b' && self.bytes.get(self.pos + 1) == Some(&b'\'') {
            self.pos += 1; // consume the leading `b`
            return self.lex_byte_char(start).map(Some);
        }

        // GH #1948: raw string literal `r"..."` / `r#"..."#`. Must
        // precede the generic ident path for the same reason as `f"`.
        if b == b'r' {
            let hashes = self.bytes[self.pos + 1..].iter().take_while(|&&c| c == b'#').count();
            if self.bytes.get(self.pos + 1 + hashes) == Some(&b'"') {
                return self.lex_raw_string(start, hashes).map(Some);
            }
        }

        // Identifier or keyword
        if b.is_ascii_alphabetic() || b == b'_' {
            return Ok(Some(self.lex_ident_or_keyword(start)));
        }

        // Numeric literal (digit-led). Could be int, float, decimal, duration.
        if b.is_ascii_digit() {
            return self.lex_number(start).map(Some);
        }

        // String literal. A run of three or more quotes opens a block
        // string; `""` is the empty string, as it always was.
        if b == b'"' {
            let fence = self.bytes[self.pos..].iter().take_while(|&&c| c == b'"').count();
            if fence >= 3 {
                return self.lex_block_string(start, fence).map(Some);
            }
            return self.lex_string(start).map(Some);
        }

        // Time literal
        if b == b'`' {
            return self.lex_time(start).map(Some);
        }

        // Operators / punctuation
        Ok(Some(self.lex_op_or_punct(start)?))
    }

    fn lex_ident_or_keyword(&mut self, start: usize) -> Token {
        while let Some(b) = self.peek() {
            if b.is_ascii_alphanumeric() || b == b'_' {
                self.pos += 1;
            } else {
                break;
            }
        }
        let text = &self.source[start..self.pos];
        let span = Span::new(start, self.pos);

        let kind = match text {
            // Declaration
            "locus" => TokenKind::Locus,
            "type" => TokenKind::Type,
            "const" => TokenKind::Const,
            "fn" => TokenKind::Fn,
            "import" => TokenKind::Import,
            // `topic` is contextually keyworded — recognized only
            // in top-level declaration position (see
            // `parse_top_decl`). Lexing it always as Ident frees
            // the identifier for use as a struct-field name etc.
            // Same pattern as `approx`/`within`/`pool`/`heap`.

            // Every other locus, lifecycle, mode, projection,
            // placement, closure, recovery, contract and bus word
            // (`run`, `epoch`, `restart`, `capacity`,
            // `publish`, `of`, `tier`, `where`, `yield`, ...) is a
            // contextual keyword: it lexes as Ident and the parser
            // recognizes it in position. See the note on `TokenKind`.

            // Statement / expression
            "let" => TokenKind::Let,
            "mut" => TokenKind::Mut,
            "if" => TokenKind::If,
            "else" => TokenKind::Else,
            "match" => TokenKind::Match,
            "for" => TokenKind::For,
            "in" => TokenKind::In,
            "while" => TokenKind::While,
            "return" => TokenKind::Return,
            "break" => TokenKind::Break,
            "continue" => TokenKind::Continue,
            "true" => TokenKind::True,
            "false" => TokenKind::False,
            "nil" => TokenKind::Nil,
            "self" => TokenKind::KwSelf,

            // (Primitive type names are NOT keywords; they fall
            // through to the `Ident` case below and are recognized
            // by the parser in type position.)

            "interface" => TokenKind::Interface,
            // F.47: `trait`, `impl`, `async`, `await`, `macro` and
            // `export` are not here: they lex as Ident.
            // `with` is NOT in this list — v1.x-VIOLATE (F.27)
            // makes it a contextual keyword inside the
            // `violate_stmt` production. It lexes as Ident so
            // `let with = ...` / `fn with(...)` stay admissible.

            // `violate` is a contextual keyword recognized only
            // as the leading token of a statement inside a locus
            // method body. Lexed as Ident; same F.10-style
            // narrowing as `fail`.
            //
            // `inline` is a contextual keyword recognized only as
            // an `epoch_spec` variant inside a closure body.
            // Lexed as Ident.
            //
            // `captures` is a contextual keyword recognized only
            // as a closure-clause leader (`captures: f1, f2 ...;`)
            // inside a closure body. Lexed as Ident.

            other => TokenKind::Ident(other.to_string()),
        };
        Token::new(kind, span)
    }

    fn lex_number(&mut self, start: usize) -> Result<Token, Diag> {
        // Detect prefixed bases: 0x, 0o, 0b
        if self.peek() == Some(b'0') {
            match self.peek_at(1) {
                Some(b'x') | Some(b'X') => {
                    self.pos += 2;
                    return self.lex_int_radix(start, 16);
                }
                Some(b'o') | Some(b'O') => {
                    self.pos += 2;
                    return self.lex_int_radix(start, 8);
                }
                // a binary prefix only where a binary digit (or `_`)
                // follows: `0B` and `0byte` are a zero of the unit `B` /
                // `byte`, as `1B` is one, never an empty binary literal
                Some(b'b') | Some(b'B') if matches!(self.peek_at(2), Some(b'0') | Some(b'1') | Some(b'_')) => {
                    self.pos += 2;
                    return self.lex_int_radix(start, 2);
                }
                _ => {}
            }
        }

        // Decimal digits (with optional underscores)
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() || b == b'_' {
                self.pos += 1;
            } else {
                break;
            }
        }

        // Float? .digit but not .. (range)
        let mut is_float = false;
        if self.peek() == Some(b'.') && self.peek_at(1).map_or(false, |b| b.is_ascii_digit()) {
            is_float = true;
            self.pos += 1; // consume .
            while let Some(b) = self.peek() {
                if b.is_ascii_digit() || b == b'_' {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }
        // Exponent: an `e` that a digit (or a sign and a digit)
        // follows. Any other `e` begins a quantity literal's unit
        // (`2EUR`), below; it used to be a malformed float.
        if matches!(self.peek(), Some(b'e' | b'E'))
            && match self.peek_at(1) {
                Some(b) if b.is_ascii_digit() => true,
                Some(b'+' | b'-') => self.peek_at(2).map_or(false, |b| b.is_ascii_digit()),
                _ => false,
            }
        {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            while let Some(b) = self.peek() {
                if b.is_ascii_digit() {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }

        let num_end = self.pos;
        let num_text: String = self.source[start..num_end]
            .chars()
            .filter(|&c| c != '_')
            .collect();

        // Suffix detection
        // `d` → decimal literal
        if self.peek() == Some(b'd') && !is_compound_alpha(self, 1) {
            self.pos += 1;
            let span = Span::new(start, self.pos);
            return Ok(Token::new(TokenKind::DecimalLit(num_text), span));
        }

        // GH #1076: a quantity literal. A name written against a decimal
        // integer is the unit of a quantity (`500ms`, `3bp`, `5kg`,
        // `1_250_000USD`), resolved in the catalogue where the literal
        // is checked: the time units are the stdlib's declarations
        // (U4), no suffix the lexer knows. An integer token followed by
        // an identifier token was a parse error everywhere, so no
        // program changes meaning. A float with a suffix stays the
        // error it was.
        if !is_float && matches!(self.peek(), Some(b) if b.is_ascii_alphabetic()) {
            let unit_start = self.pos;
            while matches!(self.peek(), Some(b) if b.is_ascii_alphanumeric() || b == b'_') {
                self.pos += 1;
            }
            let span = Span::new(start, self.pos);
            let unit = self.source[unit_start..self.pos].to_string();
            // GH #2131: a quantity literal's magnitude is a `U64`'s, so a
            // count of a quantity counting one may be past `Int`'s max;
            // the check holds the count to the integer it flows into
            let v: u64 = num_text.parse().map_err(|_| {
                Diag::lex(
                    span,
                    format!(
                        "quantity literal {num_text}{unit}: its magnitude is past the largest integer, 2^64 - 1 \
                         (18446744073709551615, a `U64`'s max)"
                    ),
                )
            })?;
            return Ok(Token::new(TokenKind::QuantityLit(v, unit), span));
        }

        let span = Span::new(start, self.pos);
        if is_float {
            let v: f64 = num_text.parse().map_err(|_| {
                Diag::lex(span, format!("invalid float literal: {}", num_text))
            })?;
            Ok(Token::new(TokenKind::FloatLit(v), span))
        } else {
            if let Ok(v) = num_text.parse::<i64>() {
                return Ok(Token::new(TokenKind::IntLit(v), span));
            }
            // GH #2121: past `Int`'s max and within 2^64 - 1, a `U64`
            // literal; past 2^64 - 1, nothing holds it.
            let v: u64 = num_text.parse().map_err(|_| {
                Diag::lex(
                    span,
                    format!(
                        "integer literal {} is past the largest integer, 2^64 - 1 \
                         (18446744073709551615, a `U64`'s max)",
                        num_text
                    ),
                )
            })?;
            Ok(Token::new(TokenKind::U64Lit(v), span))
        }
    }

    fn lex_int_radix(&mut self, start: usize, radix: u32) -> Result<Token, Diag> {
        let digits_start = self.pos;
        while let Some(b) = self.peek() {
            if b == b'_' {
                self.pos += 1;
            } else if b.is_ascii_alphanumeric() && (b as char).is_digit(radix) {
                self.pos += 1;
            } else {
                break;
            }
        }
        let text: String = self.source[digits_start..self.pos]
            .chars()
            .filter(|&c| c != '_')
            .collect();
        let span = Span::new(start, self.pos);
        if text.is_empty() {
            return Err(Diag::lex(span, "empty digits in numeric literal"));
        }
        // Radix (hex / binary / octal) literals accept the full u64
        // range and store the bit pattern as i64, so a mask or magic with
        // the top bit set (e.g. a `ring_layout magic 0xFFFF_FFFF_FFFF_FFFF`)
        // is expressible; a consumer recovers the intended value with
        // `x as u64`. Decimal literals keep the signed i64 range (see
        // lex_number). Only a value that overflows even u64 is an error.
        let v = match i64::from_str_radix(&text, radix) {
            Ok(v) => v,
            Err(_) => match u64::from_str_radix(&text, radix) {
                Ok(u) => u as i64,
                Err(_) => {
                    return Err(Diag::lex(
                        span,
                        format!(
                            "invalid integer literal: 0{:?}{}",
                            radix_prefix(radix),
                            text
                        ),
                    ));
                }
            },
        };
        Ok(Token::new(TokenKind::IntLit(v), span))
    }

    fn lex_string(&mut self, start: usize) -> Result<Token, Diag> {
        // Consume opening quote.
        self.pos += 1;
        let mut s = String::new();
        loop {
            match self.peek() {
                None => {
                    return Err(Diag::lex(
                        Span::new(start, self.pos),
                        "unterminated string literal",
                    ));
                }
                Some(b'"') => {
                    self.pos += 1;
                    let span = Span::new(start, self.pos);
                    return Ok(Token::new(TokenKind::StringLit(s), span));
                }
                Some(b'\\') => {
                    self.pos += 1;
                    match self.peek() {
                        Some(b'n') => {
                            s.push('\n');
                            self.pos += 1;
                        }
                        Some(b't') => {
                            s.push('\t');
                            self.pos += 1;
                        }
                        Some(b'r') => {
                            s.push('\r');
                            self.pos += 1;
                        }
                        Some(b'\\') => {
                            s.push('\\');
                            self.pos += 1;
                        }
                        Some(b'"') => {
                            s.push('"');
                            self.pos += 1;
                        }
                        Some(b'0') => {
                            s.push('\0');
                            self.pos += 1;
                        }
                        Some(b'x') => {
                            // \xNN — two hex digits, emits the
                            // byte directly. Common across C / Rust /
                            // Go / JS; agents reach for it reflexively
                            // for non-printables (NUL, separators, etc.).
                            self.pos += 1;
                            let h1 = self.peek().and_then(hex_digit);
                            let h2 = self.peek_at(1).and_then(hex_digit);
                            match (h1, h2) {
                                (Some(a), Some(b)) => {
                                    let byte = (a << 4) | b;
                                    if byte >= 0x80 {
                                        // High-byte \x would UTF-8-
                                        // encode as 2 bytes (Rust
                                        // String invariant) and
                                        // surprise the caller. For
                                        // raw bytes use
                                        // std::bytes::from_string on
                                        // an ASCII literal, or build
                                        // a Bytes value through the
                                        // stdlib byte API.
                                        return Err(Diag::lex(
                                            Span::new(self.pos - 2, self.pos + 2),
                                            "\\x escape only accepts ASCII bytes \
                                             (\\x00..\\x7f); for high bytes use the \
                                             std::bytes::* API",
                                        ));
                                    }
                                    self.pos += 2;
                                    s.push(byte as char);
                                }
                                _ => {
                                    return Err(Diag::lex(
                                        Span::new(self.pos - 1, self.pos + 1),
                                        "\\x escape needs two hex digits (e.g. \\x01, \\x7f)",
                                    ));
                                }
                            }
                        }
                        Some(other) => {
                            return Err(Diag::lex(
                                Span::new(self.pos - 1, self.pos + 1),
                                format!("unknown string escape: \\{}", other as char),
                            ));
                        }
                        None => {
                            return Err(Diag::lex(
                                Span::new(self.pos - 1, self.pos),
                                "string ended after backslash",
                            ));
                        }
                    }
                }
                Some(b) => {
                    // UTF-8: treat next byte sequence as one char.
                    let ch_start = self.pos;
                    let ch = self.source[ch_start..].chars().next().unwrap();
                    self.pos += ch.len_utf8();
                    s.push(ch);
                    let _ = b;
                }
            }
        }
    }

    /// Lex a raw string (spec/tokens.md § Raw strings, GH #1948): `r`,
    /// `hashes` `#`, a `"`, the body as written — no escape is read, a
    /// `\` is a backslash and `{` is text — and a `"` followed by the
    /// same number of `#`. A body holding `"` takes one or more `#`.
    fn lex_raw_string(&mut self, start: usize, hashes: usize) -> Result<Token, Diag> {
        let body_start = start + 1 + hashes + 1;
        let len = self.bytes.len();
        let mut p = body_start;
        while p < len {
            if self.bytes[p] == b'"'
                && self.bytes[p + 1..].iter().take(hashes).filter(|&&c| c == b'#').count() == hashes
            {
                let value = self.source[body_start..p].to_string();
                self.pos = p + 1 + hashes;
                return Ok(Token::new(TokenKind::StringLit(value), Span::new(start, self.pos)));
            }
            p += 1;
        }
        self.pos = len;
        let close = format!("\"{}", "#".repeat(hashes));
        Err(Diag::lex(
            Span::new(start, len),
            format!(
                "unterminated raw string literal: nothing closes it with `{close}`{}",
                if hashes == 0 {
                    " (a raw string holding a `\"` opens with `r#\"` and closes with `\"#`)"
                } else {
                    ""
                }
            ),
        ))
    }

    /// Lex a block string (spec/tokens.md § Block strings): a fence of
    /// `fence` (three or more) quotes alone at the end of its line, the
    /// body's lines, and a closing line of whitespace and the same
    /// fence. The body is raw: no escapes, no interpolation. The closing
    /// line's whitespace is stripped from every body line, a line of
    /// whitespace alone is an empty line, and the lines join with `\n`
    /// (a `\r\n` in the source is one `\n`); the line breaks after the
    /// opening fence and before the closing one are not part of the
    /// value.
    fn lex_block_string(&mut self, start: usize, fence: usize) -> Result<Token, Diag> {
        let bytes = self.bytes;
        let len = bytes.len();
        let mut p = start + fence;
        while matches!(bytes.get(p), Some(b' ' | b'\t')) {
            p += 1;
        }
        match bytes.get(p) {
            Some(b'\n') => p += 1,
            Some(b'\r') if bytes.get(p + 1) == Some(&b'\n') => p += 2,
            None => {
                self.pos = len;
                return Err(Diag::lex(Span::new(start, len), "unterminated block string"));
            }
            Some(_) => {
                self.pos = p;
                return Err(Diag::lex(
                    Span::new(start, start + fence),
                    "a block string's opening quotes end their line: its text starts on \
                     the next line (an empty string is `\"\"`)",
                ));
            }
        }
        // Body lines as byte ranges, a trailing `\r` already dropped.
        let mut lines: Vec<(usize, usize)> = Vec::new();
        loop {
            if p >= len {
                self.pos = len;
                return Err(Diag::lex(
                    Span::new(start, len),
                    format!(
                        "unterminated block string: no line closes it with {} quotes",
                        fence
                    ),
                ));
            }
            let line_start = p;
            let line_end = bytes[p..].iter().position(|&c| c == b'\n').map_or(len, |i| p + i);
            let mut q = line_start;
            while q < line_end && matches!(bytes[q], b' ' | b'\t') {
                q += 1;
            }
            let run = bytes[q..line_end].iter().take_while(|&&c| c == b'"').count();
            if run >= fence {
                if run > fence {
                    self.pos = q + run;
                    return Err(Diag::lex(
                        Span::new(q, q + run),
                        format!(
                            "a block string opened with {fence} quotes closes on a line that \
                             starts with exactly {fence}; for a line of the text that starts \
                             with {run}, open and close the string with {} or more",
                            run + 1
                        ),
                    ));
                }
                let strip = &self.source[line_start..q];
                let mut value = String::new();
                for (n, &(a, b)) in lines.iter().enumerate() {
                    if n > 0 {
                        value.push('\n');
                    }
                    let line = &self.source[a..b];
                    if line.bytes().all(|c| c == b' ' || c == b'\t') {
                        continue;
                    }
                    match line.strip_prefix(strip) {
                        Some(rest) => value.push_str(rest),
                        None => {
                            self.pos = q + fence;
                            return Err(Diag::lex(
                                Span::new(a, b),
                                "a block string's line starts left of its closing quotes: \
                                 every line of the text begins with the whitespace the \
                                 closing line begins with",
                            ));
                        }
                    }
                }
                self.pos = q + fence;
                return Ok(Token::new(TokenKind::StringLit(value), Span::new(start, self.pos)));
            }
            let body_end = if line_end > line_start && bytes[line_end - 1] == b'\r' {
                line_end - 1
            } else {
                line_end
            };
            lines.push((line_start, body_end));
            p = line_end + 1;
        }
    }

    /// B2 / G5: lex a `b"..."` bytes literal. Same escapes as
    /// strings, but UTF-8 promotion is off — `\xNN` accepts the
    /// full 0x00..0xFF range, and non-ASCII source bytes in the
    /// body emit one entry per UTF-8 byte. Callers that need
    /// arbitrary bytes used to wire through
    /// `std::bytes::from_string("...")`; B2 / G5 removes that
    /// workaround.
    fn lex_bytes(&mut self, start: usize) -> Result<Token, Diag> {
        // Consume opening quote.
        self.pos += 1;
        let mut bytes: Vec<u8> = Vec::new();
        loop {
            match self.peek() {
                None => {
                    return Err(Diag::lex(
                        Span::new(start, self.pos),
                        "unterminated bytes literal",
                    ));
                }
                Some(b'"') => {
                    self.pos += 1;
                    let span = Span::new(start, self.pos);
                    return Ok(Token::new(TokenKind::BytesLit(bytes), span));
                }
                Some(b'\\') => {
                    self.pos += 1;
                    match self.peek() {
                        Some(b'n') => {
                            bytes.push(b'\n');
                            self.pos += 1;
                        }
                        Some(b't') => {
                            bytes.push(b'\t');
                            self.pos += 1;
                        }
                        Some(b'r') => {
                            bytes.push(b'\r');
                            self.pos += 1;
                        }
                        Some(b'\\') => {
                            bytes.push(b'\\');
                            self.pos += 1;
                        }
                        Some(b'"') => {
                            bytes.push(b'"');
                            self.pos += 1;
                        }
                        Some(b'0') => {
                            bytes.push(0);
                            self.pos += 1;
                        }
                        Some(b'x') => {
                            self.pos += 1;
                            let h1 = self.peek().and_then(hex_digit);
                            let h2 = self.peek_at(1).and_then(hex_digit);
                            match (h1, h2) {
                                (Some(a), Some(b)) => {
                                    bytes.push((a << 4) | b);
                                    self.pos += 2;
                                }
                                _ => {
                                    return Err(Diag::lex(
                                        Span::new(self.pos - 1, self.pos + 1),
                                        "\\x escape needs two hex digits (e.g. \\x01, \\xff)",
                                    ));
                                }
                            }
                        }
                        Some(other) => {
                            return Err(Diag::lex(
                                Span::new(self.pos - 1, self.pos + 1),
                                format!("unknown bytes escape: \\{}", other as char),
                            ));
                        }
                        None => {
                            return Err(Diag::lex(
                                Span::new(self.pos - 1, self.pos),
                                "bytes literal ended after backslash",
                            ));
                        }
                    }
                }
                Some(b) => {
                    bytes.push(b);
                    self.pos += 1;
                }
            }
        }
    }

    /// GH #1995 S6: lex a `b'…'` byte literal into an `IntLit` holding
    /// the byte's value. The body is one printable ASCII character
    /// (`b'/'`, `b'"'`) or one escape from the `b"…"` table plus `\'`:
    /// `\n \t \r \\ \' \" \0 \xNN` (`\xNN` reaches the whole
    /// `0x00..=0xFF`). An empty body, more than one byte, a non-ASCII
    /// character and a raw control character are refused at the
    /// literal. On an error `pos` is left ON the closing quote, so the
    /// recovery step (`skip_one`) resumes just past the literal.
    fn lex_byte_char(&mut self, start: usize) -> Result<Token, Diag> {
        /// One unit of the body as written.
        enum Unit {
            Byte(u8),
            Control(u8),
            NonAscii(char),
        }
        self.pos += 1; // the opening `'`
        let mut units: Vec<Unit> = Vec::new();
        let mut bad_escape: Option<Diag> = None;
        loop {
            match self.peek() {
                None | Some(b'\n') => {
                    return Err(Diag::lex(
                        Span::new(start, self.pos),
                        "unterminated byte literal: a byte literal is one character between \
                         single quotes, like `b'a'` or `b'\\n'`",
                    ));
                }
                Some(b'\'') => break,
                Some(b'\\') => {
                    let at = self.pos;
                    self.pos += 1;
                    let byte = match self.peek() {
                        Some(b'n') => Some(b'\n'),
                        Some(b't') => Some(b'\t'),
                        Some(b'r') => Some(b'\r'),
                        Some(b'\\') => Some(b'\\'),
                        Some(b'\'') => Some(b'\''),
                        Some(b'"') => Some(b'"'),
                        Some(b'0') => Some(0),
                        Some(b'x') => {
                            let h1 = self.peek_at(1).and_then(hex_digit);
                            let h2 = self.peek_at(2).and_then(hex_digit);
                            match (h1, h2) {
                                (Some(a), Some(b)) => {
                                    self.pos += 2;
                                    Some((a << 4) | b)
                                }
                                _ => {
                                    bad_escape.get_or_insert_with(|| {
                                        Diag::lex(
                                            Span::new(at, self.pos + 1),
                                            "\\x escape needs two hex digits (e.g. \\x01, \\xff)",
                                        )
                                    });
                                    None
                                }
                            }
                        }
                        None | Some(b'\n') => continue, // unterminated, above
                        Some(_) => {
                            let shown = self.source[self.pos..].chars().next().unwrap_or('?');
                            bad_escape.get_or_insert_with(|| {
                                Diag::lex(
                                    Span::new(at, self.pos + shown.len_utf8()),
                                    format!(
                                        "unknown byte literal escape `\\{shown}`: a byte literal \
                                         takes `\\n`, `\\t`, `\\r`, `\\\\`, `\\'`, `\\\"`, `\\0` \
                                         and `\\xNN`"
                                    ),
                                )
                            });
                            self.pos += shown.len_utf8() - 1;
                            None
                        }
                    };
                    self.pos += 1;
                    if let Some(b) = byte {
                        units.push(Unit::Byte(b));
                    }
                }
                Some(b) if b >= 0x80 => {
                    let ch = self.source[self.pos..]
                        .chars()
                        .next()
                        .expect("non-ASCII leading byte implies a char");
                    self.pos += ch.len_utf8();
                    units.push(Unit::NonAscii(ch));
                }
                Some(b) if b < 0x20 || b == 0x7f => {
                    self.pos += 1;
                    units.push(Unit::Control(b));
                }
                Some(b) => {
                    self.pos += 1;
                    units.push(Unit::Byte(b));
                }
            }
        }
        // `pos` is on the closing quote.
        let literal = Span::new(start, self.pos + 1);
        if let Some(d) = bad_escape {
            return Err(d);
        }
        match units.as_slice() {
            [Unit::Byte(b)] => {
                self.pos += 1;
                Ok(Token::new(TokenKind::IntLit(*b as i64), literal))
            }
            [] if self.peek_at(1) == Some(b'\'') => {
                // `b'''`: the quote itself, unescaped
                self.pos += 1;
                Err(Diag::lex(
                    Span::new(start, self.pos + 1),
                    "a byte literal of a single quote escapes it: write `b'\\''`",
                ))
            }
            [] => Err(Diag::lex(
                literal,
                "a byte literal holds exactly one byte, and `b''` holds none",
            )),
            [Unit::NonAscii(ch)] => Err(Diag::lex(
                literal,
                format!(
                    "`{ch}` is not one byte ({} in UTF-8): a byte literal holds one ASCII \
                     character; write `\\xNN` for a single byte, or `b\"{ch}\"` for a Bytes \
                     literal of its encoding",
                    ch.len_utf8()
                ),
            )),
            [Unit::Control(b)] => Err(Diag::lex(
                literal,
                format!(
                    "a byte literal takes a printable ASCII character, and this one is the \
                     control byte 0x{b:02x}; write it as an escape (`\\n`, `\\t`, `\\r`, `\\0` \
                     or `\\x{b:02x}`)"
                ),
            )),
            many => {
                let bytes: usize = many
                    .iter()
                    .map(|u| match u {
                        Unit::NonAscii(ch) => ch.len_utf8(),
                        _ => 1,
                    })
                    .sum();
                let text = &self.source[start..self.pos + 1];
                Err(Diag::lex(
                    literal,
                    format!(
                        "a byte literal holds exactly one byte, and `{text}` holds {bytes}; \
                         write one byte per literal, or a `b\"…\"` Bytes literal for several"
                    ),
                ))
            }
        }
    }

    /// v1.x-10 lex an `f"..."` f-string. Same escape table as
    /// lex_string (`\n`, `\t`, `\r`, `\\`, `\"`, `\0`) plus `\{`
    /// and `\}` for literal braces; bare `{` opens interpolation,
    /// `{{` / `}}` are literal braces. The body is returned
    /// pre-split into FStringParts so the parser doesn't rescan.
    fn lex_fstring(&mut self, start: usize) -> Result<Token, Diag> {
        // Consume opening quote.
        self.pos += 1;
        let mut parts: Vec<FStringPart> = Vec::new();
        let mut buf = String::new();
        loop {
            match self.peek() {
                None => {
                    return Err(Diag::lex(
                        Span::new(start, self.pos),
                        "unterminated f-string literal",
                    ));
                }
                Some(b'"') => {
                    self.pos += 1;
                    if !buf.is_empty() || parts.is_empty() {
                        parts.push(FStringPart::Lit(std::mem::take(&mut buf)));
                    }
                    let span = Span::new(start, self.pos);
                    return Ok(Token::new(TokenKind::FStringLit(parts), span));
                }
                Some(b'\\') => {
                    self.pos += 1;
                    match self.peek() {
                        Some(b'n') => { buf.push('\n'); self.pos += 1; }
                        Some(b't') => { buf.push('\t'); self.pos += 1; }
                        Some(b'r') => { buf.push('\r'); self.pos += 1; }
                        Some(b'\\') => { buf.push('\\'); self.pos += 1; }
                        Some(b'"') => { buf.push('"'); self.pos += 1; }
                        Some(b'0') => { buf.push('\0'); self.pos += 1; }
                        Some(b'{') => { buf.push('{'); self.pos += 1; }
                        Some(b'}') => { buf.push('}'); self.pos += 1; }
                        Some(b'x') => {
                            self.pos += 1;
                            let h1 = self.peek().and_then(hex_digit);
                            let h2 = self.peek_at(1).and_then(hex_digit);
                            match (h1, h2) {
                                (Some(a), Some(b)) => {
                                    let byte = (a << 4) | b;
                                    if byte >= 0x80 {
                                        return Err(Diag::lex(
                                            Span::new(self.pos - 2, self.pos + 2),
                                            "\\x escape only accepts ASCII bytes \
                                             (\\x00..\\x7f); for high bytes use the \
                                             std::bytes::* API",
                                        ));
                                    }
                                    self.pos += 2;
                                    buf.push(byte as char);
                                }
                                _ => {
                                    return Err(Diag::lex(
                                        Span::new(self.pos - 1, self.pos + 1),
                                        "\\x escape needs two hex digits (e.g. \\x01, \\x7f)",
                                    ));
                                }
                            }
                        }
                        Some(other) => {
                            return Err(Diag::lex(
                                Span::new(self.pos - 1, self.pos + 1),
                                format!("unknown f-string escape: \\{}", other as char),
                            ));
                        }
                        None => {
                            return Err(Diag::lex(
                                Span::new(self.pos - 1, self.pos),
                                "f-string ended after backslash",
                            ));
                        }
                    }
                }
                Some(b'{') => {
                    if self.source.as_bytes().get(self.pos + 1) == Some(&b'{') {
                        buf.push('{');
                        self.pos += 2;
                    } else {
                        // Enter interpolation. Flush any pending literal.
                        parts.push(FStringPart::Lit(std::mem::take(&mut buf)));
                        let interp_open_pos = self.pos;
                        self.pos += 1;
                        let mut body = String::new();
                        // Quote state: every `\"` in the f-string source
                        // toggles in_str. While in_str, `{` / `}` don't
                        // affect depth — they're just chars inside an
                        // interpolated string literal. Limitation: a
                        // literal `"` cannot appear inside an Hale string
                        // inside an f-string interpolation (would require
                        // triple-escape `\\\"`); this hits the common case
                        // (call sites with string args) and leaves the
                        // rare nested-quote case as a v1 limitation.
                        let mut in_str = false;
                        let mut depth = 1usize;
                        while depth > 0 {
                            match self.peek() {
                                None => {
                                    return Err(Diag::lex(
                                        Span::new(interp_open_pos, self.pos),
                                        "unterminated interpolation in f-string",
                                    ));
                                }
                                Some(b'\\') => {
                                    self.pos += 1;
                                    match self.peek() {
                                        Some(b'"') => {
                                            body.push('"');
                                            self.pos += 1;
                                            in_str = !in_str;
                                        }
                                        Some(b'{') if !in_str => {
                                            body.push('{');
                                            self.pos += 1;
                                        }
                                        Some(b'}') if !in_str => {
                                            body.push('}');
                                            self.pos += 1;
                                        }
                                        Some(b'\\') => {
                                            // Preserve the backslash so the
                                            // inner sub-parser sees `\\`
                                            // as an escape inside a string.
                                            body.push('\\');
                                            body.push('\\');
                                            self.pos += 1;
                                        }
                                        Some(c) if in_str => {
                                            // Inside an interpolated string,
                                            // preserve `\X` raw so the inner
                                            // sub-parser's lex_string handles
                                            // it the same way a top-level
                                            // string literal would.
                                            body.push('\\');
                                            let ch = self.source[self.pos..]
                                                .chars().next().unwrap();
                                            body.push(ch);
                                            self.pos += ch.len_utf8();
                                            let _ = c;
                                        }
                                        Some(other) => {
                                            return Err(Diag::lex(
                                                Span::new(self.pos - 1, self.pos + 1),
                                                format!(
                                                    "unknown escape in f-string \
                                                     interpolation: \\{}",
                                                    other as char
                                                ),
                                            ));
                                        }
                                        None => {
                                            return Err(Diag::lex(
                                                Span::new(self.pos - 1, self.pos),
                                                "f-string ended after backslash",
                                            ));
                                        }
                                    }
                                }
                                Some(b'}') if !in_str => {
                                    depth -= 1;
                                    if depth == 0 { break; }
                                    body.push('}');
                                    self.pos += 1;
                                }
                                Some(b'{') if !in_str => {
                                    depth += 1;
                                    body.push('{');
                                    self.pos += 1;
                                }
                                Some(_) => {
                                    let ch = self.source[self.pos..]
                                        .chars().next().unwrap();
                                    body.push(ch);
                                    self.pos += ch.len_utf8();
                                }
                            }
                        }
                        // The body is trimmed, so the first
                        // *significant* byte is past any leading
                        // whitespace — count it so `f"{ x }"` still
                        // points at `x` and not at the space.
                        let lead =
                            body.len() - body.trim_start().len();
                        let body = body.trim().to_string();
                        if body.is_empty() {
                            return Err(Diag::lex(
                                Span::new(interp_open_pos, self.pos + 1),
                                "empty interpolation `{}` in f-string",
                            ));
                        }
                        parts.push(FStringPart::Interp {
                            body,
                            // +1 skips the `{`; self.pos is sitting
                            // on the closing `}`.
                            start: interp_open_pos + 1 + lead,
                            end: self.pos,
                        });
                        self.pos += 1; // consume `}`
                    }
                }
                Some(b'}') => {
                    if self.source.as_bytes().get(self.pos + 1) == Some(&b'}') {
                        buf.push('}');
                        self.pos += 2;
                    } else {
                        return Err(Diag::lex(
                            Span::new(self.pos, self.pos + 1),
                            "stray `}` in f-string — use `}}` for a literal brace",
                        ));
                    }
                }
                Some(_) => {
                    let ch = self.source[self.pos..].chars().next().unwrap();
                    self.pos += ch.len_utf8();
                    buf.push(ch);
                }
            }
        }
    }

    fn lex_time(&mut self, start: usize) -> Result<Token, Diag> {
        self.pos += 1; // consume opening backtick
        let body_start = self.pos;
        loop {
            match self.peek() {
                None => {
                    return Err(Diag::lex(
                        Span::new(start, self.pos),
                        "unterminated time literal",
                    ));
                }
                Some(b'`') => {
                    let body = self.source[body_start..self.pos].to_string();
                    self.pos += 1;
                    let span = Span::new(start, self.pos);
                    return Ok(Token::new(TokenKind::TimeLit(body), span));
                }
                Some(_) => {
                    let ch = self.source[self.pos..].chars().next().unwrap();
                    self.pos += ch.len_utf8();
                }
            }
        }
    }

    fn lex_op_or_punct(&mut self, start: usize) -> Result<Token, Diag> {
        macro_rules! emit {
            ($kind:expr, $len:expr) => {{
                self.pos += $len;
                let span = Span::new(start, self.pos);
                return Ok(Token::new($kind, span));
            }};
        }
        // 3-char operators. Match on the raw byte slice rather
        // than `&self.source[pos..pos+3]` — the latter panics when
        // pos+3 lands mid-UTF-8-codepoint, e.g. immediately before
        // a non-ASCII char in a String literal (brained F.9 — the
        // opening `(` of `println("─x")` reaches here with the
        // next bytes being `("` + the first byte of `─`).
        // All multi-char ops are pure ASCII, so a non-ASCII byte
        // in the window guarantees no match.
        if self.bytes.len() >= self.pos + 3 {
            let b3 = &self.bytes[self.pos..self.pos + 3];
            if matches!(b3, b"..=") {
                emit!(TokenKind::DotDotEq, 3);
            }
        }
        // 2-char operators — same byte-slice approach.
        if self.bytes.len() >= self.pos + 2 {
            let b2 = &self.bytes[self.pos..self.pos + 2];
            match b2 {
                b"==" => emit!(TokenKind::EqEq, 2),
                b"!=" => emit!(TokenKind::NotEq, 2),
                b"<=" => emit!(TokenKind::LtEq, 2),
                b">=" => emit!(TokenKind::GtEq, 2),
                b"&&" => emit!(TokenKind::AndAnd, 2),
                b"||" => emit!(TokenKind::OrOr, 2),
                b"<<" => emit!(TokenKind::Shl, 2),
                b">>" => emit!(TokenKind::Shr, 2),
                b"+=" => emit!(TokenKind::PlusEq, 2),
                b"-=" => emit!(TokenKind::MinusEq, 2),
                b"*=" => emit!(TokenKind::StarEq, 2),
                b"/=" => emit!(TokenKind::SlashEq, 2),
                b"%=" => emit!(TokenKind::PercentEq, 2),
                b"&=" => emit!(TokenKind::AmpEq, 2),
                b"|=" => emit!(TokenKind::PipeEq, 2),
                b"^=" => emit!(TokenKind::CaretEq, 2),
                b"~~" => emit!(TokenKind::TildeTilde, 2),
                b"->" => emit!(TokenKind::Arrow, 2),
                b"<-" => emit!(TokenKind::LeftArrow, 2),
                b"=>" => emit!(TokenKind::FatArrow, 2),
                b"::" => emit!(TokenKind::ColonColon, 2),
                b".." => emit!(TokenKind::DotDot, 2),
                b"??" => emit!(TokenKind::QuestionQuestion, 2),
                _ => {}
            }
        }
        // 1-char operators
        let b = self.peek().unwrap();
        match b {
            b'+' => emit!(TokenKind::Plus, 1),
            b'-' => emit!(TokenKind::Minus, 1),
            b'*' => emit!(TokenKind::Star, 1),
            b'/' => emit!(TokenKind::Slash, 1),
            b'%' => emit!(TokenKind::Percent, 1),
            b'=' => emit!(TokenKind::Eq, 1),
            b'<' => emit!(TokenKind::Lt, 1),
            b'>' => emit!(TokenKind::Gt, 1),
            b'!' => emit!(TokenKind::Bang, 1),
            b'&' => emit!(TokenKind::Amp, 1),
            b'|' => emit!(TokenKind::Pipe, 1),
            b'^' => emit!(TokenKind::Caret, 1),
            b'~' => emit!(TokenKind::Tilde, 1),
            b'?' => emit!(TokenKind::Question, 1),
            b':' => emit!(TokenKind::Colon, 1),
            b';' => emit!(TokenKind::Semi, 1),
            b',' => emit!(TokenKind::Comma, 1),
            b'.' => emit!(TokenKind::Dot, 1),
            b'{' => emit!(TokenKind::LBrace, 1),
            b'}' => emit!(TokenKind::RBrace, 1),
            b'(' => emit!(TokenKind::LParen, 1),
            b')' => emit!(TokenKind::RParen, 1),
            b'[' => emit!(TokenKind::LBracket, 1),
            b']' => emit!(TokenKind::RBracket, 1),
            b'@' => emit!(TokenKind::At, 1),
            b'#' => emit!(TokenKind::Hash, 1),
            b'$' => emit!(TokenKind::Dollar, 1),
            b'\'' => Err(Diag::lex(
                Span::new(self.pos, self.pos + 1),
                "unexpected `'`: Hale has no character literals; a byte is `b'a'` (an `Int`) \
                 and text is `\"a\"`",
            )),
            other => {
                let span = Span::new(self.pos, self.pos + 1);
                Err(Diag::lex(
                    span,
                    format!("unexpected byte: {:?}", other as char),
                ))
            }
        }
    }
}

/// Parse a single ASCII hex digit (0-9 / a-f / A-F) into its
/// 0..=15 value. Used by the `\xNN` string escape recognizer.
fn hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn radix_prefix(r: u32) -> &'static str {
    match r {
        16 => "x",
        8 => "o",
        2 => "b",
        _ => "",
    }
}

fn is_compound_alpha(lx: &Lexer, offset: usize) -> bool {
    matches!(
        lx.bytes.get(lx.pos + offset),
        Some(b) if b.is_ascii_alphanumeric() || *b == b'_'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(s: &str) -> Vec<TokenKind> {
        lex(s)
            .expect("lex failed")
            .into_iter()
            .map(|t| t.kind)
            .collect()
    }

    #[test]
    fn lex_keywords() {
        let ks = kinds("locus fn main self");
        assert_eq!(
            ks,
            vec![
                TokenKind::Locus,
                TokenKind::Fn,
                TokenKind::Ident("main".into()),
                TokenKind::KwSelf,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn lex_string() {
        let ks = kinds(r#""hello, world""#);
        assert_eq!(
            ks,
            vec![
                TokenKind::StringLit("hello, world".into()),
                TokenKind::Eof,
            ]
        );
    }

    /// GH #1948: `r"…"` reads no escape; `r#"…"#` carries a `"`.
    #[test]
    fn lex_raw_string() {
        let ks = kinds(r####"r"a\b{c}" r#"say "hi"\n"# r"" r##"x"#y"## r x"####);
        assert_eq!(
            ks,
            vec![
                TokenKind::StringLit(r"a\b{c}".into()),
                TokenKind::StringLit(r#"say "hi"\n"#.into()),
                TokenKind::StringLit(String::new()),
                TokenKind::StringLit(r##"x"#y"##.into()),
                TokenKind::Ident("r".into()),
                TokenKind::Ident("x".into()),
                TokenKind::Eof,
            ]
        );
        let err = lex(r##"let s = r#"open"; "##).unwrap_err();
        assert!(err[0].message.contains("unterminated raw string"), "{:?}", err);
    }

    /// `0B` and `0byte` are a zero of a unit named `B` / `byte`, as `1B`
    /// is one; only a binary digit (or `_`) after `0b` / `0B` makes a
    /// binary literal (a downstream handoff: `0B` lexed as an empty binary
    /// literal, "empty digits").
    #[test]
    fn zero_then_a_b_unit_is_a_number_and_a_name() {
        let ks = kinds("0B 0byte 0b1 0B_1 0b0");
        assert!(matches!(&ks[0], TokenKind::QuantityLit(0, u) if u == "B"), "{ks:?}");
        assert!(matches!(&ks[1], TokenKind::QuantityLit(0, u) if u == "byte"), "{ks:?}");
        assert!(matches!(ks[2], TokenKind::IntLit(1)), "{ks:?}");
        assert!(matches!(ks[3], TokenKind::IntLit(1)), "{ks:?}");
        assert!(matches!(ks[4], TokenKind::IntLit(0)), "{ks:?}");
    }

    #[test]
    fn lex_int() {
        let ks = kinds("42 0xff 0b1010 0o17");
        assert_eq!(
            ks,
            vec![
                TokenKind::IntLit(42),
                TokenKind::IntLit(255),
                TokenKind::IntLit(10),
                TokenKind::IntLit(15),
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn lex_byte_literal() {
        // GH #1995 S6: `b'…'` is an IntLit of the byte's value
        let ks = kinds(r#"b'/' b'a' b'"' b' ' b'\n' b'\t' b'\r' b'\\' b'\'' b'\"' b'\0' b'\x7f' b'\xFF' b"x" b"#);
        assert_eq!(
            ks,
            vec![
                TokenKind::IntLit(47),
                TokenKind::IntLit(97),
                TokenKind::IntLit(34),
                TokenKind::IntLit(32),
                TokenKind::IntLit(10),
                TokenKind::IntLit(9),
                TokenKind::IntLit(13),
                TokenKind::IntLit(92),
                TokenKind::IntLit(39),
                TokenKind::IntLit(34),
                TokenKind::IntLit(0),
                TokenKind::IntLit(127),
                TokenKind::IntLit(255),
                TokenKind::BytesLit(b"x".to_vec()),
                TokenKind::Ident("b".into()),
                TokenKind::Eof,
            ]
        );
        // the span is the whole literal, which is what fmt writes back
        let toks = lex("x == b'/'").unwrap();
        assert_eq!(toks[2].span, Span::new(5, 9));
    }

    #[test]
    fn byte_literal_refusals() {
        let one = |src: &str| {
            let err = lex(src).unwrap_err();
            assert_eq!(err.len(), 1, "one diagnostic for {src:?}: {err:?}");
            err[0].message.clone()
        };
        assert!(one("let c = b'';").contains("holds exactly one byte, and `b''` holds none"));
        assert!(one("let c = b'ab';").contains("`b'ab'` holds 2"));
        assert!(one("let c = b'\\n\\t';").contains("holds 2"));
        let m = one("let c = b'é';");
        assert!(m.contains("`é` is not one byte (2 in UTF-8)") && m.contains("\\xNN"), "{m}");
        assert!(m.contains("b\"é\""), "{m}");
        assert!(one("let c = b'\t';").contains("control byte 0x09"));
        assert!(one("let c = b'\\q';").contains("unknown byte literal escape `\\q`"));
        assert!(one("let c = b'\\x4';").contains("two hex digits"));
        assert!(one("let c = b''';").contains("write `b'\\''`"));
        assert!(one("let c = b'a\nlet d = 1;").contains("unterminated byte literal"));
        // a lone quote: no character literals (the second `'` is its own error)
        let err = lex("let c = 'a';").unwrap_err();
        assert!(err[0].message.contains("no character literals"), "{err:?}");
    }

    #[test]
    fn lex_decimal() {
        let ks = kinds("1.5d 0.05d");
        assert_eq!(
            ks,
            vec![
                TokenKind::DecimalLit("1.5".into()),
                TokenKind::DecimalLit("0.05".into()),
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn lex_duration() {
        // A time literal is a quantity literal: the unit's name as
        // written, which the stdlib's time catalogue resolves (U4).
        let ks = kinds("100ms 5s 1s 3min");
        assert_eq!(
            ks,
            vec![
                TokenKind::QuantityLit(100, "ms".into()),
                TokenKind::QuantityLit(5, "s".into()),
                TokenKind::QuantityLit(1, "s".into()),
                TokenKind::QuantityLit(3, "min".into()),
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn lex_operators() {
        let ks = kinds("== != ~~ -> +=");
        assert_eq!(
            ks,
            vec![
                TokenKind::EqEq,
                TokenKind::NotEq,
                TokenKind::TildeTilde,
                TokenKind::Arrow,
                TokenKind::PlusEq,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn lex_comments() {
        let ks = kinds("locus // a line comment\nfn /* block */ main");
        assert_eq!(
            ks,
            vec![
                TokenKind::Locus,
                TokenKind::Fn,
                TokenKind::Ident("main".into()),
                TokenKind::Eof,
            ]
        );
    }

    fn block(src: &str) -> String {
        match &kinds(src)[..] {
            [TokenKind::StringLit(s), TokenKind::Eof] => s.clone(),
            other => panic!("not one string: {other:?}"),
        }
    }

    fn block_err(src: &str) -> String {
        match lex(src) {
            Err(d) => d[0].message.clone(),
            Ok(t) => panic!("lexed: {t:?}"),
        }
    }

    /// The closing line's whitespace is stripped from every line; the
    /// line breaks after the opening fence and before the closing one
    /// are not part of the value; deeper lines keep their surplus.
    #[test]
    fn block_string_strips_the_closing_indent() {
        let src = "\"\"\"\n        fn main() {\n            println(1);\n        }\n        \"\"\"";
        assert_eq!(block(src), "fn main() {\n    println(1);\n}");
    }

    /// A blank line before the closing fence ends the value with a
    /// line break; whitespace-only lines are empty, whatever their width.
    #[test]
    fn block_string_blank_lines() {
        assert_eq!(block("\"\"\"\n    a\n\n    \"\"\""), "a\n");
        assert_eq!(block("\"\"\"\n    a\n  \n      \n    b\n    \"\"\""), "a\n\n\nb");
        assert_eq!(block("\"\"\"\n\"\"\""), "");
        assert_eq!(block("\"\"\"\n\n\n\"\"\""), "\n");
    }

    /// The body is raw: a backslash is a backslash, braces are text,
    /// and quotes need no escape.
    #[test]
    fn block_string_has_no_escapes() {
        let src = "\"\"\"\n  let s = \"a\\n{b}\\\"\";\n  \"\"\"";
        assert_eq!(block(src), "let s = \"a\\n{b}\\\"\";");
    }

    /// A body holding a line that starts with three quotes opens with
    /// a longer fence; mid-line quotes never close.
    #[test]
    fn block_string_longer_fence() {
        let src = "\"\"\"\"\n    let s = \"\"\"\n        x\n        \"\"\";\n    \"\"\"\"";
        assert_eq!(block(src), "let s = \"\"\"\n    x\n    \"\"\";");
        assert_eq!(block("\"\"\"\n  say \"\"\"hi\"\"\"\n  \"\"\""), "say \"\"\"hi\"\"\"");
    }

    /// `\r\n` line ends are one `\n`; tokens follow the closing fence
    /// on its line.
    #[test]
    fn block_string_crlf_and_what_follows() {
        let ks = kinds("f(\"\"\"\r\n    a\r\n    b\r\n    \"\"\");");
        assert_eq!(ks[2], TokenKind::StringLit("a\nb".into()));
        assert_eq!(ks[3], TokenKind::RParen);
        assert_eq!(ks[4], TokenKind::Semi);
    }

    /// `""` stays the empty string next to the new form.
    #[test]
    fn empty_string_is_not_a_fence() {
        assert_eq!(kinds("\"\""), vec![TokenKind::StringLit(String::new()), TokenKind::Eof]);
    }

    #[test]
    fn block_string_refusals() {
        assert!(block_err("\"\"\"abc\n\"\"\"").contains("opening quotes end their line"));
        assert!(block_err("\"\"\"\n  a\n").contains("unterminated block string"));
        assert!(block_err("\"\"\"\n  a\n    \"\"\"").contains("starts left of its closing quotes"));
        // tabs and spaces are compared byte for byte
        assert!(block_err("\"\"\"\n\ta\n    \"\"\"").contains("starts left of its closing quotes"));
        let e = block_err("\"\"\"\n  a\n  \"\"\"\"");
        assert!(e.contains("5 or more"), "{e}");
    }
}
