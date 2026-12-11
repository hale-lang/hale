//! Canonical Hale keyword lists — the single source of truth for tooling
//! that needs to know "what's a keyword": syntax highlighters (the docs
//! site `docs/hale-highlight.js`, the README SVG generator
//! `tools/hale_svg.py`) and the `pond/heron` tree-sitter grammar.
//!
//! Hale has two kinds of keyword, stored differently in the compiler:
//!
//!   - **hard** — reserved in the lexer ([`crate::lexer`]); each lexes to
//!     its own `TokenKind`, never `Ident`.
//!   - **contextual** — lexed as an identifier and recognized by the
//!     parser only in position, which frees the word for ordinary
//!     identifier use elsewhere (e.g. `topic`, `shm_ring`, `params`).
//!
//! Highlighters want the union ([`all`]). Literals (`true`/`false`/`nil`)
//! and primitive type names are coloured separately and aren't listed.
//!
//! `tests/keyword_sync.rs` keeps this honest: it verifies every
//! [`HARD_KEYWORDS`] entry really lexes to a non-`Ident` token and every
//! [`CONTEXTUAL_KEYWORDS`] entry lexes to `Ident`, and it regenerates the
//! highlighter keyword blocks from [`all`] (run with `UPDATE_KEYWORDS=1`
//! to bless). Add a keyword here and the test points at what's stale.

/// Reserved keywords — each lexes to its own `TokenKind` (never `Ident`).
/// Mirrors the match in `lexer.rs` (minus the `true`/`false`/`nil`
/// literals, which highlighters colour as literals, not keywords).
pub const HARD_KEYWORDS: &[&str] = &[
    "locus", "type", "const", "fn", "import",
    "let", "mut", "if", "else", "match", "for", "in", "while",
    "return", "break", "continue", "self", "interface",
    // F.47: `trait`, `impl`, `async`, `await` and `macro` (reserved for
    // future use) and `export` (an annotation name, `@export`) are
    // ordinary identifiers, in neither list. So is `module` (F.57: the
    // `module NAME { … }` declaration was removed).
];

/// Contextual keywords — lexed as `Ident`, coloured as keywords (matching
/// `pond/heron`). Recognized by the parser in position; the parser still
/// matches the strings inline, so this list is for tooling, not parsing.
pub const CONTEXTUAL_KEYWORDS: &[&str] = &[
    // Friction sweep 2026-10-12: the locus-member, lifecycle,
    // projection, closure, recovery, contract, bus and statement words
    // that introduce syntax in one position each and are names everywhere
    // else (spec/tokens.md § Reserved words).
    "params", "contract", "bus", "capacity", "as_parent_for", "indexed_by",
    // GH #1951 item 3 (F.52): `x?: T clearable`, after an optional
    // field's type only.
    "clearable",
    "birth", "accept", "release", "run", "drain", "dissolve", "on_failure",
    "projection", "rich", "chunked", "recognition", "tier",
    "closure", "epoch", "persists_through", "resets_on", "resets_per_epoch",
    "restart", "restart_in_place", "quarantine", "reorganize", "bubble",
    "expose", "consume", "inferred",
    "subscribe", "publish", "on", "of",
    "yield", "terminate", "where",
    "topic", "ring_layout", "as", "main",
    "bindings", "birth_check", "placement",
    "cooperative", "pinned", "pool", "core", "cores", "heap",
    "topology", "node", "l3", "reserve", "replicas",
    // Phase 4 (C2): `fleet locus NAME { … }` and its placement's `host("…")`.
    "fleet", "host",
    "fixed_cell", "shared_slab", "spillover", "summary_only", "cap",
    "payload", "subject",
    "captures", "inline", "tick", "duration", "explicit", "approx", "within",
    "with", "violate", "fail", "until",
    "sum", "prod", "or", "fallible",
    "unix", "shm_ring", "role", "listen", "connect", "slot_count",
    "on_overflow", "block", "drop",
    // `@form(heap)`'s slot clause (`heap jobs of Job ordered_by min priority;`).
    "ordered_by",
    // GH #1106, #1417: the surface path's knobs (`api::serve(…, bound:,
    // on_full:)`).
    "api", "bound", "on_full", "refuse",
    // GH #1109: a role's hierarchy (`role trader includes viewer;`).
    "includes",
    // F.69 (LN4): a principal and its hierarchy (`principal operator holds
    // reviewer;`), and the locus annotation naming one (`@runs_under(P)`).
    "principal", "holds", "runs_under",
    // F.69 (LN4): the temporal claims (`require always(P) invariant Q`,
    // `require before(e₁, e₂)`, `forbid concurrent(e₁, e₂)`), their counts
    // and events, and a predicate's `and`.
    "always", "before", "concurrent", "invariant", "and", "at",
    "published", "pending", "delivered", "sending", "born", "ran", "ended",
    "deliver", "teardown",
    // F.69 (LN4): progress and conservation (`require eventually(P) under
    // fair(G) decreases V`, `require conserves(C) across G`, `tokens(…)`).
    "eventually", "under", "fair", "decreases", "conserves", "across", "tokens",
    // GH #1417: a surface's rows (`api NAME { rpc L::f requires: [r]; }`,
    // `@rpc`), and a hub binding's `requires:`.
    "rpc", "requires",
    "intra_process", "intra_machine", "cross_machine", "zero_copy",
    // GH #382: claims surface (phases 1-5) + effect families.
    "group", "claims", "forbid", "reaches", "via", "may_be_empty",
    "domain", "edges", "bound", "require", "cover", "count",
    "during", "avoiding", "seed",
    // F.69 (GH #2223): a group declaration's set difference
    // (`group g = program except { … };`).
    "except",
    // GH #409: constitutions — a named claimset shared across
    // entrypoints, composed per environment.
    "constitution", "extends", "adopt",
    // GH #1076: the unit dialect's declarations (`UNIT_DIALECT_KEYWORDS`).
    "unit", "quantity", "point", "distinct",
    // GH #1076: a scalar's clause names, words of its `{ }` block only.
    "range", "round", "origin",
    // GH #1076: the policies a narrowing's `or` ends in (and a `round:`
    // clause names): the checker reads the word where it ends the `or`.
    "floor", "ceil", "trunc", "half_even", "half_up", "clamp", "wrap",
    // The `or` dispositions the parser reads after `or`.
    "raise", "discard", "wait",
];

/// GH #1076: the unit dialect's declaration words: `unit` at the top
/// level, and a scalar's kind right after a `type` declaration's `=`.
/// All four are in [`CONTEXTUAL_KEYWORDS`]; the editor completes them.
/// The clause names (`range`, `round`, `origin`) are words of a
/// scalar's `{ }` block only: highlighters colour them, the editor
/// does not complete them.
pub const UNIT_DIALECT_KEYWORDS: &[&str] = &["unit", "quantity", "point", "distinct"];

/// The union of [`HARD_KEYWORDS`] and [`CONTEXTUAL_KEYWORDS`], sorted and
/// deduped — exactly what a syntax highlighter colours as a keyword.
pub fn all() -> Vec<&'static str> {
    let mut v: Vec<&'static str> = HARD_KEYWORDS
        .iter()
        .chain(CONTEXTUAL_KEYWORDS.iter())
        .copied()
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}
