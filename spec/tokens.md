# Lexical structure

This document specifies the lexical layer of Hale: the set of
tokens the lexer produces and feeds to the parser. The formal
grammar in `grammar.ebnf` is defined over these tokens.

## Source encoding

Source files are UTF-8 encoded. File extension: `.hl`.

Outside string literals and comments, only ASCII characters are
permitted. The framework's mathematical primitives are spelled
out as ASCII names; the renderer can produce Unicode for human
display, but the source is ASCII-only. This commitment serves the
agent-first authorship principle (no symbol-input friction) and
simplifies tooling.

## Whitespace

- Spaces, tabs, carriage returns, and newlines are whitespace.
- Whitespace separates tokens but is otherwise insignificant.
- No off-side rule (no Python-style indentation).
- Newlines are not statement terminators; semicolons are required.

## Comments

- Line comment: `// ...` to end of line.
- Block comment: `/* ... */`. Block comments do not nest in v0.
- Doc comment: `///` lines directly above a declaration attach to
  it. `/** */` stays reserved for a future block form. § Doc comments
  below has the rules.

### Doc comments

GH #1674. A **doc comment** is the run of lines between two tokens
that each begin, after indentation, with `///` (and not `////`, which
is an ordinary comment). Its **text** is those lines, each with the
`///` and one space after it removed, joined by a line feed, with
leading and trailing blank lines dropped. Blank lines and ordinary
comments may sit among the doc lines and after them; they are not
part of the text.

The lexer skips a doc comment like any comment: it is never a token,
so it changes nothing the grammar reads. The parser attaches it, by
position, to the declaration it stands in the head of: before the
declaration's name, after the `;`, `,`, `{` or `}` that ends what
comes before. Annotations, modifiers and keywords in that head do
not separate a doc from its declaration, so a doc may stand above
`@rpc(requires: [clerk])` or between it and `fn`. The declarations a
doc comment documents:

- a `type`, each field of a record and each variant of an enum (an
  error class's variant among them);
- a `fn`, free or a locus member (an rpc handler among them), and
  each of its parameters;
- a `locus` and each of its params;
- an `api` surface and each `rpc` row of it;
- a `const`, an `interface` and each of its methods, a `topic`, a
  `role` and a `principal`;
- a `group`, a `constitution` and each of its claims, and each claim
  of a `claims { }` block: what a group means, what a constitution
  promises, a claim's sentence of intent (GH #2231). The text is no
  part of the law: a constitution's identity digests its clauses'
  forms, never their docs.

A doc comment anywhere else documents nothing: before a statement,
a lifecycle hook, a block, an `import`, or at the end of a file. So
does a `///` after code on its own line, which would otherwise read
as documenting the code before it. Such a comment is a **warning**,
never an error: "this doc comment documents nothing: …" (or "this
doc comment follows code on its line, …"), and the program means
what it meant without it. A seed's own files are warned about; an
imported seed's are its own check's.

What reads the text: the documents a surface generates (spec/api.md §
Documenting a surface), the editor's hover, and `hale doc`
(spec/testing.md), which renders a seed's reference: its groups and
constitutions among the declarations, each claim under its
constitution or its main locus with its doc. The text is
prose, never shape: no digest, shape hash or identity covers it.

## Identifiers

- Match: `[a-zA-Z_][a-zA-Z0-9_]*`.
- Case conventions are enforced by lints, not the lexer:
  - `PascalCase` for type names, locus names, interface names.
  - `snake_case` for variables, fields, function names.
  - `SCREAMING_SNAKE_CASE` for constants.
- Hard keywords (see below) are not legal identifiers. Contextual
  keywords are: each is a keyword only in the position that gives it
  meaning, and an identifier everywhere else.

There is **no escaped-identifier form**: a reserved word cannot be
spelled as a name by quoting, prefixing or backslashing it. The only
fix for a collision is a different name.

A hard keyword written where a name belongs — a `params` field, a
local, a `fn` / method / parameter, a struct field, a locus or type
name — is a parse error reported **once, at the word**, naming the
word and the declaration it was written in:

```text
work.hl:8:9: parse error: `while` is a reserved word and cannot name
a params field; rename it (Hale has no escaped-identifier form —
spec/tokens.md lists every reserved word)
```

The parser then resumes as if the declaration had been named, so the
rest of the file still parses and the one error is not followed by the
consequences of the abandoned declaration (a later `}` reported as a
stray token, a literal of the type reported as a block, the same word
reported again at every use site). Every use of the SAME word as a
name after the first is part of that one mistake and is not reported
again. This section is the canonical list the diagnostic points at.

## Reserved words (keywords)

Hale has two kinds of keyword (decision F.43):

- **Hard keywords** lex as their own tokens and are never names: the
  declaration keywords and the statement / expression keywords.
- **Contextual keywords** lex as identifiers and are recognized only
  in the position that gives them meaning. Everywhere else they are
  ordinary names: a field, a `params` field, a parameter, a local, an
  enum variant, a struct-literal field, a member read, a `fn`. Every
  family below other than the declaration and statement / expression
  words is contextual, and each section says where its words are
  keywords.

The list is pinned: [`keywords.txt`](./keywords.txt) holds every hard
and contextual keyword, a test holds it equal to the compiler's, and a
change to it is a decision entry in `decisions.md` and a CHANGELOG
fragment (STABILITY.md § Keywords).

Two declarations of a contextual word stay refused, because the name
would collide with the syntax the word introduces at the use site:

- a **locus method** named like a lifecycle hook or the failure
  handler (`fn run()`, `fn on_failure()` inside a locus) — that name
  IS the hook:

  ```text
  work.hl:2:8: parse error: a locus method cannot be named `run`: that
  name is the `run` lifecycle hook — declare the hook as `run() { … }`
  (no `fn`), or rename the method. …
  ```

- a **free fn** named like a recovery statement (`fn restart(…)`) —
  `restart(x);` at statement head is the recovery statement, so a call
  to the fn could not be written as one. A locus method of the name is
  reached through a receiver and stays legal.

### Declaration keywords (hard)

```
locus           type            const           fn
import          interface
```

`export` is no keyword (F.47): `@export` is an annotation, read as the
identifier `export` after `@` like every other annotation name (§
Annotation inventory), and `export` is free as a name elsewhere.

`module` is not a keyword (F.57): the `module NAME { … }` declaration
was removed, and `module` lexes as an ordinary identifier, so a local,
a field, a parameter or a fn may be named `module`. A program that
still writes `module NAME {` at top-level declaration position is
refused there with one located error (a module is a directory,
reached by `import`).

`interface` (F.20) declares a structural interface — a named set
of method signatures. Any locus whose method set is a superset
structurally satisfies the interface (no `impl I for L`
declaration). Phase A (typecheck) and Phase B (codegen vtable
dispatch) both shipped 2026-05-11; interface values are usable as
fn params, fn returns, locus param/field values, and
`@form(vec)` cell elements. Interface elements in tuples / fixed
arrays remain gated on the broader composite-construction
coercion design (same gap as tuple-of-`LocusRef` escape).

`perspective` is no keyword, and neither are `reperspective`,
`serves`, `serialize_as` and `stable_when`: perspectives were
removed (F.55), and each is an ordinary identifier. A program that
still writes one of the removed forms — `perspective P { … }`, a
`: serves P` clause, a `perspective(P)` type or `reperspective
self.<field> as <Impl>;` — gets a located parse error naming the
replacement: declare an `interface` and take it as a param, generic
where the implementation's type matters.

### Locus member keywords (contextual)

```
params          contract        bus             capacity
as_parent_for   indexed_by
```

`params`, `contract`, `bus` and `capacity` are keywords at
locus-member position, where each introduces its block. `capacity` introduces an
F.22 `capacity { ... }` block carrying
zero or more `pool X of T;` / `heap Y of T;` slot declarations.
`as_parent_for` and `indexed_by` are keywords only
in slot-clause position inside a capacity block: `pool P of T
as_parent_for ChildL;` (v1.x-4 — share the slot's allocator with
a child locus's same-named slot at accept time) and `pool P of T
indexed_by field;` (v1.x-FORM-4 — names the hashmap key field on
a `@form(hashmap)` cell type), and after a struct field's type,
`checks: bounded[Check; 16] indexed_by name;` (a wire map, spec/api.md §
Codecs), there followed by `-> <field>` for a map of values
(`indexed_by name -> status`).
The slot-kind words `pool` and `heap` are **contextual idents** —
they lex as ordinary Idents and the parser recognizes them only
in slot-decl head position inside a capacity block. So
`fn pool_alloc(...)`, `let heap = ...`, and `type Heap { ... }`
all stay admissible outside capacity blocks. Same F.10-style
narrowing the closure-keyword family uses for `approx` / `within`.

### Lifecycle keywords (contextual)

```
birth           accept          release         run
drain           dissolve        on_failure
```

Keywords at locus-member position, where each introduces its hook
(`run() { … }`, `accept(c: Child) { … }`, `on_failure(c: Child)
{ … }`); `birth` and `dissolve` also name an `epoch` spec inside a
closure body, and a `@phase_effects( … )` key or a claim's `during`
phase names any of them. A field, parameter, local or free fn may be
named `run`; a locus METHOD may not (above).

### `mode` (not a keyword)

`mode` is not a keyword (F.61): it lexes and parses as an ordinary
identifier in every position, a locus method's name included. At
locus-member position, `mode NAME` followed by `(`, `->` or `{` is
refused there with one located error naming the `fn` to write:

```text
work.hl:4:5: parse error: locus modes were removed in 0.38: write `fn rebalance(...)` (a mode compiled as an ordinary method; spec/decisions.md F.61)
```

### Projection-class keywords (contextual)

```
projection      rich            chunked         recognition
tier
```

Keywords in a locus header's post-`:` list (`locus Cache : tier 1,
projection rich`); `rich`, `chunked` and `recognition` also in type
position when a `<` follows (`rich<Sample>`).

### Placement keywords (F.31)

```
placement       cooperative     pinned          pool        core        cores
topology        node            l3              reserve     replicas
```

`placement` introduces the `placement { }` block on `main
locus` (F.31); `topology` introduces the `topology { }` block
(topology Phase 1b). `cooperative` / `pinned` are
placement-spec keywords inside `placement { }`. `pool`, `core`,
and `cores` are **contextual idents** — recognized only as
kwarg names inside `cooperative(pool = X)` /
`pinned(core = N)` / `pinned(cores = A..B | A..=B | {a, b, c})`
placement specs (topology Phase 1a). Phase 1b adds
`pinned(node = N)` / `pinned(l3 = name)`, plus the `topology`,
`node`, `l3`, and `reserve` block keywords. Phase 1c adds
`replicas` (a second `pinned(...)` kwarg, e.g. `pinned(cores =
A..B, replicas = K)`). All are contextual idents — outside their
positions they lex as ordinary Idents
and can name fns / vars / fields (same F.10-style narrowing the
closure keyword family uses). Note L3-domain names go
through the identifier rule, so a **hard** keyword (e.g. `match`)
can't name a domain — use a plain identifier. `cores` range
bounds and set elements are integer literals; the range reuses
the expression tokens `..` (exclusive) / `..=` (inclusive).

`schedule` is no keyword (F.56): the pre-F.31 `: schedule
cooperative | pinned` per-locus annotation no longer exists.
Placement is a `main`-only deployment seam (`bindings`'s
sibling), not a per-locus annotation.

### Closure keywords (contextual)

```
closure         epoch           persists_through    resets_on
resets_per_epoch
```

`closure` is a keyword at locus-member position (`closure NAME
{ … }`); the other four lead a clause inside a closure body — `epoch`
when an epoch spec follows it, the three lists when their `(` does.

`approx` and `within` are **contextual keywords**, recognized
only inside a `closure { ... }` block body (and only in the
specific positions the closure-assertion grammar admits them).
They lex as ordinary Idents elsewhere, so `fn approx(...)` and
`let within = ...` are admissible outside closure bodies. Same
F.10-style narrowing the framework vocabulary uses
post-dot. Shipped 2026-05-11; resolves
`notes/hale-friction.md` 2026-05-10
`closure-keyword-shadows-helper-ident`.

`captures` and `inline` (v1.x-VIOLATE, F.27) are
**contextual keywords**. `captures` is recognized only as a
clause keyword inside `closure { ... }` body, in the
`captures: f1, f2 ... ;` production. `inline` is recognized
only as an `epoch_spec` variant (immediately after `epoch` in
a closure clause). Both lex as ordinary Idents elsewhere — so
`let captures = ...` and `fn inline(...)` stay admissible
outside closure bodies. Same F.10-style narrowing.

### Recovery primitives (contextual)

```
restart         restart_in_place    quarantine      reorganize
bubble
```

Keywords at statement head when a `(` follows (`restart(c) for 3;`,
`bubble(err);`), and as event names in `persists_through( … )` /
`resets_on( … )`. Elsewhere they are names (`self.restart`, `let
restart = …`, `fn restart()` in a locus); a free fn may not take one
(above).

`violate` (v1.x-VIOLATE, F.27) is a **contextual keyword**:
recognized only as the leading token of a statement inside a
locus method body (the `violate_stmt` production in
`grammar.ebnf` § 13). Outside that position it lexes as an
ordinary Ident, so `let violate = ...` and `fn violate(...)`
stay admissible. The optional trailing `with` in
`violate NAME with EXPR;` is the previously-reserved keyword
`with` (no longer reserved-for-future-use); recognized only as
the separator before the payload expression in this production.

### Contract keywords (contextual)

```
expose          consume         inferred
```

Keywords inside a `contract { }` block (`expose` / `consume` at a
member's head) and after a `params` / `contract` head's `:`
(`inferred`).

### Bus keywords (contextual)

```
subscribe       publish         on              of
where
```

Keywords inside a `bus { }` block (`subscribe` / `publish` at a
member's head, `of type T` after the subject, `where key == …` on a
keyed subscription), in a capacity slot (`heap items of T`), in a
claim (`publish T;` / `subscribe T;` grants, `bound C <= N on paths
from G`) and after a binding entry (`where same_process`). `publish`
is also an effect-class name and an `@effects(publish: { … })` key.

### Statement / expression keywords (hard)

```
let             mut             if              else
match           for             in              while
return          break           continue        true
false           nil             self
```

These are hard keywords. `tier` moved to the projection-class words
(contextual); `in` after `.` is a member name (`d.in(s)`), and
`locus` and `type` are member names after `.` too (`err.locus`).

Bindings are immutable by default. `let mut x = ...` declares a
mutable binding; reassignment via `x = ...` is permitted. Without
`mut`, reassignment is a compile-time error.

`self` is meaningful only inside a lifecycle block, a locus `fn`,
or a closure block. It refers to the enclosing locus's own params
and contract-exposed state. Outside such a block, `self` is a
parse error.

### Predefined type names (NOT keywords)

```
Int             U64             I32             U32
I16             U16             I8              U8
Float           Decimal         U256            I256
String          Bool            Time            Duration
Bytes           BytesView       StringView      BytesMut
```

`U256` / `I256` (GH #1934) are the 256-bit integers; in expression
position `U256::f` and `I256::f` name the functions of `std::u256` and
`std::i256` (`U256::from_int(5)`, `U256::parse(s) or ...`), and they
have no literal of their own (spec/types.md § U256 and I256). `U64`
(GH #2121) is the 64-bit unsigned integer: `U64::f` names the functions
of `std::u64`, an integer literal whose place is a `U64` is one, and a
decimal integer literal past `Int`'s max (`2^63` through `2^64 - 1`) is
one by itself; past `2^64 - 1` it is a lex error (spec/types.md § U64).
`I32`, `U32`, `I16`, `U16`, `I8` and `U8` (GH #2132) are the
fixed-width integers: `U8::f` names the functions of `std::u8` (and so
on), and an integer literal whose place is one is one, held to its
range where it is written (spec/types.md § Fixed-width integers).

`BytesView` / `StringView` (F.30) are non-owning views over a
`BytesBuilder`'s buffer; `BytesMut` (#3) is a raw `{ptr, len}`
writable/readable window (a `Topic.write` ring slot or a
`MirrorRing` window). See `spec/types.md`. `Time` and `Duration`
are declared by the stdlib's seed (`type Duration = quantity Int in
ns;`, `type Time = point Duration;`, spec/units.md § The stdlib's
time catalogue); a type position reads either name as that
declaration, whose values keep the primitive's representation.

PascalCase per the type-name convention. The lexer emits these
as `Ident` tokens; the parser recognizes them by name in **type
position only**. In expression / namespace position, these names
are unreserved — `time::sleep` is a regular path because `time`
(lowercase) is an ordinary identifier. This eliminates the
lexical collision between primitive type names and stdlib
namespace names that would otherwise occur.

Shadowing a predefined type name with a user-defined type
(`type Int = ...`) is permitted by the grammar but produces a
compiler warning. A scalar declaration (a quantity, a point, an
identity, a range) or a `unit` of such a name is an error
(spec/units.md § The laws, law 12).

### Reserved for future use

None. `trait`, `impl`, `async`, `await` and `macro` were reserved here
with no grammar; F.47 unreserved all five, and each is an ordinary
identifier, free as a field, parameter, local, type or fn name. A
feature that ever takes one of them takes it as a contextual keyword
(F.43).

(`with` and `where` left this list earlier: v1.x-VIOLATE recognizes
`with` as a contextual keyword inside the `violate_stmt` production,
and Form K recognizes `where` as the suffix keyword on
`binding_entry` carrying operational constraints.)

`yield` is a statement keyword (m26b) — explicit
cooperative yield point; lowers to a bus-queue drain in
codegen. Listed under cooperative-scheduler keywords.

`terminate` is a statement keyword — ends the
current locus's lifecycle from inside one of its own methods
(the locus analogue of `return`). Only valid inside a locus
method body. See spec/semantics.md § "terminate".

### Cooperative-scheduler keywords (contextual)

```
yield
terminate
```

Keywords at statement head when `;` follows (`yield;`,
`terminate;`); names everywhere else (`fn yield_now()`, `let
terminate = …`, `self.terminate`).

### Fallible / error-addressing keywords (v1.x-FORM-1)

```
fallible        fail            or              raise
```

All four are **contextual keywords**, recognized only in the
positions described below. Outside those positions they lex as
ordinary `Ident` tokens, so existing code that uses
`let fail = ...`, `fn or_else(...)`, or `let raise = ...` stays
admissible.

- **`fallible`** — recognized only immediately after a function
  declaration's return type and before its body, in the
  `fallible_marker = "fallible" "(" type_expr ")"` production.
  Marks the function as one whose call sites MUST address the
  error. *Permitted at declaration sites: free fns + stdlib-
  synthesized methods over `@form(...)` containers; rejected at
  typecheck on user-declared locus methods per the two-channel
  rule (see `spec/semantics.md` § "Fallible call semantics"
  § "Where each channel lives").*
- **`fail`** — recognized only as the leading token of a
  statement inside a fallible-fn body. Exits via the error
  path, attaching the expression as the typed payload.
  Symmetric to `return`.
- **`or`** — recognized as a postfix on any expression of
  fallible type (the `or_clause` production). Four RHS forms:
  `or raise` (propagate one frame up the call stack),
  `or discard` (swallow the error and produce Unit — on a
  value-bearing call only as a whole statement, where the value
  is dropped too; refused where the value is used; sugar for the
  old `or noop(err)`), `or fail <expr>` (B3 / G6 —
  diverge like `raise` but with a fresh payload of the enclosing
  fallible fn's declared error type), `or <expression>`
  (substitute), `or <handler-call>` (hand off).
- **`raise`** — recognized only as the immediate RHS of `or`.
  Diverges the expression by re-entering the fallible-return
  shape of the enclosing `fallible(E)` fn, with the payload
  carried into the enclosing fn's error sret slot. Past every
  enclosing fallible frame — at the implicit main locus's
  root boundary — the runtime panics via `lotus_root_panic`.
  The value-error channel is orthogonal to the closure-
  violation channel; `or raise` does **not** enter the
  `bubble` / `on_failure` machinery by default. See
  `spec/semantics.md` § "Fallible call semantics" for the
  full two-channel semantics.

The implicit binding `err` is in scope on the RHS of an `or`
clause and resolves to the fallible call's payload value
(typed as the fn's `fallible(T)` marker). This is a typecheck
rule, not a lexer rule — `err` lexes as an ordinary identifier
everywhere; the typechecker just introduces it as a binding in
the `or` RHS scope.

Rule of thumb for use:
- A stdlib fn whose failure carries useful diagnostic context
  returns `fallible(T)` with a named payload type T.
- A stdlib fn whose "failure" is a benign not-found case (and
  whose successful value has a natural default like 0 or "")
  uses the sentinel-with-discriminator idiom instead
  (`parse_int` / `can_parse_int`). Not every stdlib fn is
  fallible — the marker is reserved for true error paths.

### Unit dialect words (GH #1076)

```
unit            quantity        point           distinct
```

All four are **contextual keywords** (spec/units.md
§ Declarations), each recognized in one position and an ordinary
`Ident` everywhere else, so a local, field, parameter, `fn` or
method may still be named by any of them:

- **`unit`** — at top level, when a name and then `=` or `;`
  follow it: `unit ms = 1_000 us;`, `unit tick;`.
- **`quantity`**, **`point`**, **`distinct`** — right after a
  `type` declaration's `=`, when a type expression follows:
  `type Money = quantity Int in cent;`. `type P = point;` still
  aliases a type named `point`.

`range`, `round` and `origin` name the clauses of a scalar type's
`{ }` block (`type Byte = Int { range: 0..256; }`) and are not
words anywhere else. `in` stays a hard keyword; after `.` it is a
member name, so `d.in(s)` is an ordinary method call.

### Surface words (GH #1417)

```
api             rpc             requires
```

All three are **contextual keywords** (spec/api.md § Surfaces and
their rows), each recognized in its positions and an ordinary `Ident`
everywhere else:

- **`api`** — at top level, when a name and then `{` follow it: `api
  Public { … }` declares a surface. It stays an ordinary identifier
  elsewhere, as the `api::serve` path head (the `bindings { api: … }`
  entry head of the retired structural path is refused, spec/semantics.md
  § The api binding).
- **`rpc`** — at the head of a row inside an `api` block (`rpc
  Orders::place;`), and as the annotation `@rpc` on a locus fn.
- **`requires`** — after a row's handler, inside `@rpc( … )`, and
  among a hub binding's clauses: `requires: [trader]`.

`api::serve( … )` is a call whose arguments after the surface and the
transport are named (`as:`, `receivers:`, `bound:`, `on_full:`); no
other call takes named arguments (spec/api.md § Serving).
`serve` itself is no keyword: the call is recognized by its path, and
`serve` is a name everywhere. Nor are `http`, `principals` and
`roles` (F.56): `http` is the stdlib module of the `http::Rpc`
transport, and `principals:` and `roles:` are ordinary params of the
transports and hubs.

### Fleet words (phase 4)

```
fleet           host
```

Both are **contextual keywords** (spec/verification.md § Fleet
composition), ordinary names everywhere else:

- **`fleet`** — at top level, directly before `locus`: `fleet locus
  Prod { … }` declares a deployment of other seeds' mains. A fleet is
  a locus KIND, beside `main`.
- **`host`** — in a placement entry inside a fleet locus, once per host
  the param runs an instance on: `orders: host("box-a");`,
  `gw: host("box-a"), host("box-b");`. A fleet's other placement, `replicas(n)`,
  reuses the placement word.

## Operators

### Arithmetic

```
+   -   *   /   %
```

### Comparison

```
==  !=  <   >   <=  >=
```

### Logical

```
&&  ||  !
```

### Bitwise

```
&   |   ^   <<  >>  ~
```

### Assignment

```
=   +=  -=  *=  /=  %=  &=  |=  ^=
```

### Closure / approximation

```
~~          equivalent to `approx`; tests value approximate-equal
            within a stated tolerance band. Used in closure tests.
```

### Bus send

```
<-          Send a typed message on a declared bus subject:
            `"subject" <- value;`. The left side names a subject
            declared in the locus's `bus { publish ... }`; the
            right side is the typed payload. Same Erlang-shape
            as `Pid ! Msg`; one-direction (subscribe is
            declarative, not an operator).
```

### Member access / call / index

```
.   ::  (   )   [   ]
```

### Type / generic

```
<   >   ->  =>  :   ::
```

(Note: `<` and `>` are overloaded between comparison and generic
arguments. The parser disambiguates contextually.)

### Punctuation

```
;   ,   {   }
```

### Annotation prefix (v1.x-FORM-1)

```
@
```

`@` introduces a decorator-shaped annotation that decorates the
declaration immediately following it. v1 recognizes one such
annotation: `@form(<name>, <args>...)`, which sits above a
`locus` declaration and picks an efficient lowering (see
`spec/forms.md`).

Lexically, `@` is a single-character punctuation token. The
parser routes the following `form` ident as a contextual
keyword in this position only.

Reserved for future annotation surfaces; user-defined
annotations are not in v1.

### Reserved (no v0 meaning)

```
#   $   ?   ??  ?:
```

One position gives `?` a meaning: after a record field's name, `x?: T`
declares an optional field (spec/types.md § Optional fields, F.52).
Anywhere else, after a type (`T?`) included, it is a parse error.

## Literals

### Integer literals

- Decimal: `0`, `42`, `1_000_000` (underscores permitted as digit
  separators).
- Hexadecimal: `0xFF`, `0x1A_2B`.
- Octal: `0o755`.
- Binary: `0b1010_1010`. The prefix `0b` / `0B` begins a binary literal only when a binary digit (or `_`) follows it; otherwise the `0` is a decimal zero and the letters after it are a unit (`0B` is zero of a unit `B`, `0byte` zero of `byte`, as `1B` is one).
- There is no type suffix. A decimal integer written against a name
  is a decimal literal (`d`) or a quantity literal (any other name,
  the time units among them), below; a radix integer followed by a
  name is a parse error.
- Byte: `b'/'`, `b'a'`, `b'\n'`, `b'\xff'` (GH #1995). One byte
  between single quotes, after a `b`, is an integer literal of the
  byte's value: `b'/'` is `47`, and it is an `Int` wherever an
  integer literal is legal (an operand, an arm's pattern, a
  constant, an array element). The body is one printable ASCII
  character (`0x20..=0x7e`; `b'"'` needs no escape) or one escape:
  `\n`, `\t`, `\r`, `\\`, `\'`, `\"`, `\0`, or `\xNN` for any
  byte `0x00..=0xff` (the `b"..."` table, below, plus `\'`). The
  lexer refuses, at the literal, an empty `b''`, a body of more
  than one byte (`b'ab'`, `b'\n\t'`), a non-ASCII character
  (`b'é'` is two bytes in UTF-8: write `\xNN`, or `b"é"` for a
  `Bytes` of its encoding), a raw control character, an unknown
  escape, and an unescaped quote (`b'''`). Outside a byte literal
  `'` is not a token: there are no character literals.

### Float literals

- Decimal: `3.14`, `1.0e-3`, `2.5E+10`. An `e` or `E` is an exponent
  only when a digit, or a sign and a digit, follows it.
- There is no type suffix: but for the decimal literal's `d`
  (below), a float written against a name is a parse error.

### Quantity literals (GH #1076)

- A decimal integer immediately followed, with no space, by a name:
  `500ms`, `3bp`, `5kg`, `2min`, `1_250_000USD`, `2EUR`. One token,
  carrying the magnitude and the unit's name as written. Integer
  magnitudes only. The lexer knows no unit: which one the name is,
  a unit of the stdlib's time catalogue or one a program declares,
  is the catalogue's to say where the literal is checked (U4).
- The unit is named in the units' own namespace, never a local's:
  a quantity literal is its unit's component's quantity, at the
  quantity's denomination when it is a whole count of it (`1000mg`
  of a quantity in grams is 1) and else at its unit (`5mg`),
  converted at compile time into the denomination it
  flows into (spec/units.md § Literals). A
  unit no `unit` declares is refused at the literal.

### Decimal literals

- Suffix `d`: `1.50d`, `0.05d`. Used for the built-in `decimal`
  type (fixed-precision, no float artifacts; same semantics as
  the `shopspring/decimal` Go library).

### Time / duration literals

- A duration literal is a quantity literal of a unit of the stdlib's
  time catalogue (`std::time`, spec/units.md § The stdlib's time
  catalogue): `ns`, `us`, `ms`, `s`, `min`, `h`, `day`. Examples:
  `100ms`, `5s`, `2min`, `1day`. It is a `Duration`, its value its
  length in nanoseconds (`100ms` is 100,000,000), which the catalogue
  computes; a program's own unit of the time component (`unit tick =
  10 ms;`) writes `5tick` the same way. One magnitude, one unit: a
  span of mixed units is a sum (`1h + 30min`).
- `d` is the Decimal literal's and `day` is the day: `3d` is the
  Decimal `3`, as it always was, and no unit may be named `d`
  (spec/units.md, law 11). `m` is no unit: `5m` is refused as a unit
  no catalogue declares, the message saying minutes are `min`.
- A compound such as `1h30m` is one magnitude and the unit `h30m`,
  which no catalogue declares: the check refuses it as a literal of
  several units and says the sum to write (`1h + 30min`).
- A unit declaration's factor and a denomination read the magnitude
  and the unit as written (spec/units.md § Declarations): `unit tick
  = 100ms;` parses as `unit tick = 100 ms;`.
- Time literals: ISO-8601 UTC between backticks: `` `2026-05-08T12:00:00Z` ``,
  `` `2026-09-14T08:30:15.25Z` `` (a fraction of one to nine digits; the
  `Z` is optional; an offset is a compile error). Parsed at check time
  into an instant (GH #607).

### String literals

- Double-quoted: `"hello"`. Standard escape sequences:
  `\n`, `\t`, `\r`, `\\`, `\"`, `\'`, `\0`, and `\xNN` for
  ASCII bytes 0x00..=0x7f (added 2026-05-16; useful for
  separators like `"a\x01b"`). High bytes (`\x80`+) are
  rejected with a message pointing at `std::bytes::*` — the
  Rust String invariant would UTF-8-encode them as two bytes
  and surprise the caller. No `\u{NNNN}` Unicode escape at
  v1; agents needing non-ASCII drop to byte literals.
- A plain literal may span lines: a line break inside the quotes is
  part of the value, as written, with no indentation stripped and
  the escapes still read (the DNA's own sources do this for short
  fixtures). Multi-line text that is itself a program, a query or a
  document is a **block string** (below); a short text whose
  backslashes are its own (a regex, a Windows path) is a **raw
  string** (below).
- F-strings (v1.x-10): `f"hello {name}"` — interpolates Hale
  expressions inside `{...}`, each rendered via the same
  formatter `println` uses. `{{` and `}}` are literal braces.
  Plain `"..."` strings keep `{` and `}` as ordinary characters
  for back-compat (no breaking change). Interpolation accepts
  any expression; types are converted with `to_string`.

  Whitespace immediately inside the braces is trimmed, so
  `f"{ x }"` and `f"{x}"` are the same. An empty interpolation
  (`f"{}"`) is a lex error: there is no positional-argument form
  for it to refer to.

  A string literal may appear inside an interpolation
  (`f"{lower("ADA")}"`) — the lexer tracks quote state while
  scanning for the closing brace, so braces inside that string do
  not close the interpolation.

  **Format specs** (GH #469): an interpolation may end with
  `:spec`, giving

  ```text
  spec := [[fill]align] [width] ["." precision] [kind]
  align := "<" | "^" | ">"
  kind  := "x" | "X" | "?"
  ```

  The `:` that opens a spec is the **last top-level one** that is
  not part of a `::` path separator and not inside brackets or a
  string — so `f"{std::str::lower(s):>8}"` splits once, correctly.

  - `width` pads to at least that many **bytes** and never
    truncates. Absent an explicit alignment, numbers pad on the
    left and everything else pads on the right.
  - `fill` is only recognised when an alignment follows it, which
    is what keeps `{x:8}` a width rather than a fill of `8`.
  - `precision` applies to `Float` and `Decimal` only; `Decimal`
    is rendered through the exact fixed-point path, not via
    `f64`. Maximum 17.
  - `kind` `x` / `X` renders an `Int` or a `U64` in hexadecimal,
    from the unsigned bit pattern (so `-1` is `ffffffffffffffff`, as
    is `U64::max()`), and a fixed-width integer from its own width's
    bits (`-5` as an `I8` is `fb`, GH #2132).
  - `kind` `?` (RFC #2035, decisions F.54) renders any printable
    value in its **structural** form, `Name { field: v }` /
    `Enum::Variant(p)`, past every `@display` template at every
    depth; a `String` inside a composite is quoted and a composite
    over 32 elements truncated, as always (spec/semantics.md §
    Rendering values as text). It takes a width, a fill and an
    alignment (`{m:>40?}`), and no precision.

  A spec that is ungrammatical is a **parse** error; a spec that is
  grammatical but does not apply to the value's type (hex of a
  `String`, a precision on an `Int`) is a **type** error.

  **Lint — a plain string that looks interpolated.** Because a
  plain `"..."` keeps `{` and `}` as ordinary characters, writing
  `println("x={x}")` compiles, runs, and prints the braces. The
  checker emits a **warning** naming the f-string form when a
  plain string literal passed to `print` / `println` contains
  `{name}` **and** `name` resolves to a binding in scope.

  The in-scope condition is what makes it a lint rather than a
  heuristic: `println("{}")`, `println("{\"a\": 1}")` and prose
  about a template placeholder name nothing and stay quiet. It is
  a warning, never an error — printing braces around a word that
  happens to also be a local is unusual, not illegal. `{{`
  anywhere in the literal suppresses it, since that spelling
  signals the author knows the syntax.

### Raw strings

A raw string (GH #1948, 2026-11-15) is `r` before the opening quote:
`r"C:\temp\new"`, `r"^\d+\.\d+$"`. Nothing in it is an escape — a
`\` is a backslash — and `{` is text, so it reads exactly as written.
It ends at the first `"`. A text that holds a `"` puts one or more `#`
between the `r` and the quote and closes with a `"` followed by as
many: `r#"say "hi""#`, and `r##"a "# inside"##` for a body holding
`"#`. This is Rust's spelling, also Python's `r"…"` for the
no-`#` form.

- The value is a `String`, the same token as a `"..."` literal
  (`STRING_LIT`): it goes wherever a string literal does.
- It may span lines; a line break inside it is part of the value, as
  written, with no indentation stripped. Multi-line text that indents
  with the code is a block string.
- There is no `fr"` or `br"` form. A `r` followed by anything but `"`
  or `#…"` is the identifier `r`.
- A raw string nothing closes is a lex error that names the closing
  quote it looks for.

`hale fmt` keeps it as written, like every other token.

### Block strings

A block string is a raw, multi-line string literal. It is for text
that has its own syntax — Hale source written into a test fixture, a
SQL query, a JSON document — which an escaped one-line string turns
into `\"` and `\n` soup:

```hale,fragment
const PROGRAM: String = """
    fn main() {
        println("a\n{b}");
    }

    """;
```

Its value is the program exactly as it reads, ending in one line
break (the blank line before the closing fence): the escaped string
`"fn main() {\n    println(\"a\\n{b}\");\n}\n"`. The rules:

- **Fences.** It opens with a run of three or more `"` (the *fence*)
  that ends its line: only spaces and tabs may follow it before the
  line break, and the text starts on the next line. It closes at the
  first line whose first characters, after spaces and tabs, are a run
  of exactly as many `"`; whatever follows that run on the line is
  ordinary source (`""";`, `""")`, `""",`). A closing line whose run
  is longer than the fence is a lex error that names the fence to use.
  `""` is still the empty string: a block string needs three.
- **A longer fence for quotes.** A `"""` in the middle of a line is
  text. A line of the text that starts with a run of `"` as long as the
  fence would close it, so such a body opens and closes with a longer
  fence: `""""` carries a body holding a `"""` block string of its own.
- **Indentation.** The whitespace before the closing fence is stripped
  from every line of the text. Each line that is not blank must start
  with exactly that whitespace, byte for byte (a tab is not four
  spaces); a line that starts left of it is a lex error at that line.
  Whitespace beyond it is kept. A line of spaces and tabs alone is an
  empty line, however wide.
- **Line breaks.** The lines join with `\n`, and a `\r\n` in the
  source is one `\n`. The break after the opening fence and the break
  before the closing line are not part of the value, so the value ends
  with a line break only when a blank line stands before the closing
  fence. A body of no lines, or of one blank line, is `""`.
- **Raw.** No escape is processed — a `\` is a backslash — and `{` is
  text: there is no interpolation. Any UTF-8 is text.
- **Kind.** The value is a `String`, the same token as a `"..."`
  literal (`STRING_LIT`), so a block string goes wherever a string
  literal does: an argument, a `const`, a `match` arm. There is no
  `f"""` or `b"""` form.

`hale fmt` moves a block string with the code around it: the closing
fence stands one level deeper than the line the literal opens on, and
every line of the text keeps its distance from the fence, which is
what keeps the value. The formatter's re-lex gate holds a block string
to its value rather than its raw text.

Why this spelling. The lexer had two string bodies, the escaped
`"..."` (with `f""` and `b"` prefixes) and the backtick span of time
literals and field tags; it had no raw form, and earlier drafts of this
section listed `r"..."` and `"""..."""` aspirationally. A raw block
answers the text it exists for: embedded Hale, SQL and JSON carry
escapes of their own (`\n` inside a Hale string, `\"` inside JSON), so
a block that processed escapes would double every backslash in them,
and a raw `r"..."` on one line would still be one line (it was added
later, GH #1948, for the one-line case: a regex or a path). The fence is
the string's own quote, so the literal reads as a string; its length
grows instead of a `#` count (Rust's `r#"`), so a body holding the
form itself needs no other punctuation; and the indentation is the
closing fence's, so the text indents with the code that holds it. The
fence-length and closing-indent rules are C# 11's raw string literals;
the closing-indent rule is also Swift's and Java's text blocks'.

### Boolean literals

- `true`, `false`.

### Nil literal

- `nil`. Represents the absent value of an option type. Distinct
  from numeric zero or empty string.

### Bytes literals

- `b"..."` — byte-string literal. Same escape table as `STRING_LIT`
  (`\n`, `\t`, `\r`, `\\`, `\"`, `\0`, `\xNN`), but the body is
  raw bytes — **no UTF-8 promotion**, so `\xNN` accepts the full
  `0x00..0xFF` range (unlike the string literal which clamps at
  `\x7f`). Embedded NULs are preserved; the value's length is
  carried alongside the byte buffer, so `len(b)` and
  `std::bytes::at(b, i)` work over the entire literal. Codegen
  lowers via `lotus_bytes_from_buf(arena, src, len)`, which
  copies the source bytes into the caller's arena.

  Use cases: binary protocol headers / framing, magic bytes,
  embedded fixtures. Earlier code reached for
  `std::bytes::from_string("...")`, which only worked for ASCII;
  the `b"..."` form replaces that workaround end-to-end.

## Built-in identifiers (not keywords)

These identifiers have semantic meaning in the standard library
and are conventionally reserved, but are not parser-reserved
keywords:

```
B               c               sigma           phi
k_max           span_max
sum             prod            min             max
length          empty
print           println         eprint          eprintln
to_string       len             abs
starts_with     contains        ends_with
check_closures  Int             Float
```

`Int(x)` (v1.x-11) is a built-in cast — explicit Float → Int
narrowing via `fptosi` (truncate toward zero). Int arg is the
identity; other types reject. There is no implicit Float → Int
conversion; the user must commit via this constructor-shaped
call. `Float(x)` is its widening twin — Int → Float via `sitofp`,
Float arg the identity, other types reject. These two are the only
casts; the remaining primitive-type names are types and nothing
else. `to_string(x)`, `len(x)`, `abs(x)`, `min(a, b)`, `max(a, b)`,
`starts_with(s, p)`, `contains(s, p)` and `ends_with(s, p)` are
similarly bare-name builtins, as is `check_closures()` at statement
position. `ends_with` (GH #1995) answers only where the program
declares no fn of that name: the name was free before it was a
builtin, so a program's own `fn ends_with` keeps it, and it is not
among the claimed names below.

**A bare builtin call is the same call in either position.** In
statement position the expression is evaluated and its value
discarded, so `len(s);`, `Int(3);` and `min(1, 2);` are legal (if
pointless) statements rather than a narrower vocabulary: a name the
compiler answers in expression position it answers here too. The
four printers and `check_closures()` return no value and so are
statement-position-only. (A `bounded[T; N]` list's operations are
its methods, F.66, with `xs.push(x)` / `xs.at(i)` / `xs.set(i, x)`
carrying an `or` disposition because they are fallible.)

#### Names a free `fn` may not take (GH #863, GH #880)

These names are **claimed at the call site**, ahead of any user
declaration:

```
sum             prod            min             max
abs             to_string       Int             Float
len             starts_with     contains
print           println         eprint          eprintln
check_closures  __fmt
```

`sum(` and `prod(` have their own production at expression head
(the closure-assertion accumulators — see
[`semantics.md` § Closure-test evaluation](semantics.md)).
`min`, `max`, `abs`, `to_string`, `Int`, `Float`, `len`,
`starts_with` and `contains` are answered by a call-expression
arm that matches the callee name before it consults the
program's free fns. `check_closures` is answered the same way at
statement position. `__fmt` is what an f-string interpolation
desugars into.

A declaration of one of those names could therefore never be
reached, so a **free `fn` may not take it** — the parser refuses
the declaration, at the name:

    `abs` is a built-in call form and cannot name a fn; rename it
    (every `abs(...)` call site lowers to the builtin, so the
    declaration could never be reached …)

The four printers are claimed for the opposite reason, and it is
the stronger one: they resolve through the program's fns *first*,
and the Hale-source standard library is merged into the **same
global fn namespace**. A `fn print(a: Int)` therefore captures
the library's own `print("…")` calls, and a program that never
mentions `print` again fails to build with ``fn `print` arg 0
type mismatch: expected Int, got String``. Whether a given
printer is reachable that way is an accident of what the library
happens to call today, so all four are claimed.

The rule is on the **declaration**, not the name. A locus
method and an `interface` method may both still be called `sum`, `len` or `contains` — they are
reached through a receiver (`self.sum()`, `b.len()`), which no
builtin claims, and the standard library's own `mirror_ring.hl`
and `bytes_builder.hl` declare `fn len()`.

Everything else in this section's table stays available to a
free `fn`. `B`, `c`, `sigma`, `phi`, `k_max`, `span_max`,
`length` and `empty` are conventionally reserved but no call
site dispatches on them. The accumulator vocabulary (`count`,
`mean`) is recognized only inside a closure assertion, and the
names of a `bounded[T; N]` list's operations (`count`, `clear`,
`truncate`, `push`, `at`, `set`) only after a `.` on a list (F.66). The rest of the element-chain vocabulary (`map`,
`filter`, `into`, `any`, `all`, `first`, `find`, `each`, `take`,
`skip`, `enumerate`, `sort_into`, `reverse_into`,
`group_count_into` — [`semantics.md` § Element
chains](semantics.md)) is recognized only after a `.`.

#### A fn named after a `bounded` operation (GH #892, F.66)

A `bounded[T; N]` list's operations are its methods (`xs.count()`,
spec/types.md § bounded[T; N]), and no fn of a program's is called
on a value, so a free `fn` of any of the six names is the program's
own and its free calls are its, whatever they are handed — a list
included:

```hale
type Window { id: String; samples: bounded[Int; 8]; }

fn count(xs: bounded[Int; 8]) -> Int { return 8801; }

fn main() {
    let mut w = Window { id: "w1" };
    w.samples.push(1) or raise;
    println(count(w.samples));      // 8801 — the declaration
    println(w.samples.count());     // 1 — the list's operation
}
```

`hale check` and `hale build` resolve each call to the same thing by
its spelling alone. A free call of one of the names that no
declaration answers is refused, spelling the method when its first
argument is a list (`push(xs, x)` → `xs.push(x)`).

Until F.66 the operations were free intrinsics that dispatched on
their first argument's type, so a declaration over a list had to
*shadow* the intrinsic for its own `bounded[T; N]` (element type and
capacity included, so a user's `fn count` could not capture the
standard library's calls on lists of its own); before GH #892 the
intrinsic silently took the call. With the operation in method
position there is nothing for a declaration to shadow and nothing of
the library's for it to capture.

Method position is the list's throughout: `f.get(i)` and the
element-chain terminals (`f.filter(…).count()`) are reached through
a receiver, which no free `fn` claims.

Until GH #863 / GH #880 the declaration was accepted and the
divergence appeared later, in one of two shapes. `hale check`
passed and `hale build` refused the program with an unlocated
`unsupported in codegen v0` (`len`, `starts_with`, `contains`,
`print`, `eprintln`, `check_closures`, `__fmt`); or the program
BUILT and silently ran the builtin instead of the body — a wrong
answer with no diagnostic anywhere (`abs`, `to_string`, `Int`,
`Float`, and a two-arg `min` / `max`).

`print` and `println` are built-in functions, always in scope
without an `import`. They write to stdout. `print` does not
emit a trailing newline; `println` does. They accept any number
of arguments of any displayable type and concatenate.

`publish` is a built-in function in scope inside any locus
that declares matching `bus { publish SUBJECT of type T; }`.
The compiler verifies the subject and type at each call site.
Out of scope in loci with no publish declaration.

The framework names `(B, c, σ, φ)` use ASCII spellings in source:
`B`, `c`, `sigma`, `phi`. The framework's `k_max` is `k_max` or
its named alias `span_max`.

## Tokenization rules

- Longest match: `==` is one token, not `=` followed by `=`.
- Hard keywords win over identifiers: `match` is the keyword, never
  an identifier. A contextual keyword (`run`, `epoch`, `restart`)
  lexes as an identifier, and the parser reads it as the keyword
  only in its position.
- Numeric literals are recognized greedily up to the first
  non-numeric character (after handling `0x`, `0o`, `0b`
  prefixes, decimal point, exponent, and type suffix).
- Comments never reach the token stream, doc comments included: the
  parser attaches `///` text by position (see § Doc comments above).

## Reserved character classes

The following characters are not part of any token in v0 and are
lexer errors if encountered outside a string or comment:

```
` (outside time literal)    \   (vertical bar mid-token, not || or |=)
' (outside a byte literal)
```

(Backticks are reserved for time literals only; bare backslash
outside a string literal is illegal.)


## Annotation inventory

Annotations are `@`-prefixed contextual idents (never reserved
words), so a program may still use these names as identifiers.
They attach to the declaration that follows.

| annotation | attaches to | meaning |
|---|---|---|
| `@ffi("c")` | free fn | external C-ABI binding |
| `@export` | fn / locus | WASM module export; persistent singleton |
| `@form(kind)` | locus | storage form (vec / hashmap / set / ring_buffer / lru_cache / heap) |
| `@locality(tier)` | locus | placement locality tier |
| `@bounded` | locus | opt into the memory-bound proof |
| `@unbounded` | fn | acknowledge intentional unbounded allocation |
| `@hot` | fn | certify a hot path (promotes advisories to errors) |
| `@vectorize` / `@vectorize(min_width: N)` | fn | every innermost loop must be vectorized on the build's target, at least `N` lanes wide when given (spec/semantics.md § Vectorized loops) |
| `@budget(alloc_per_call = N, stack_bytes = N, block_points = N, publish = N, fanout = N)` | fn | quantitative budgets, comma-separated |
| `@effects(none: {…})` | fn | forbid effect classes, checked transitively |
| `@phase_effects(phase: {…}, …)` | locus | per-lifecycle-phase effect contract |
| `@effects(causes: {…})` | fn | effect classes this fn may cause via bus edges |
| `@supervised` | locus | every locus in the subtree has a failure policy |
| `@sealed` | locus | this locus's `params` are readable only from inside it |
| `@repo(T)` | locus | the locus is where `T`'s state lives; held to the method set and the state classes (spec/api.md § Repositories) |
| `@idempotent` / `@not_idempotent` | fn | a `@repo` method's marker: repeating the write is, or is not, safe |
| `@raise` | free fn | the conversion an `or raise` applies from the fn's one parameter's type to its result's; implies `@effects(none: {syscall, publish, spawn, block})` (spec/semantics.md § `or` disposition) |
| `@secret` | fn param | **lint**: flags a value reaching a publish or log/file sink in the same body |
| `@effects(publish: {…})` | fn | the allowed publish set |
| `@effects(depends: {…})` | locus | complete set of subjects that may transitively reach any handler |
| `@effects(is: {…})` | fn | classify this fn as a source of the named effect classes |
| `@effects(only: {…})` | fn | CLOSED contract — the inferred set must be a subset of these |
| `@no_syscall` `@no_block` `@no_ffi` `@no_publish` `@no_spawn` `@no_recursion` `@deterministic` | fn | sugar for the `@effects(none: …)` forms |
| `@no_panic` | fn | no reachable trap (disposition coverage — a different analysis) |
| `@rpc` / `@rpc(requires: [ROLE, …])` | locus fn | a row of the seed's default surface (spec/api.md) |

The fn CONTRACT annotations — `@unbounded`, `@hot`, `@budget(...)`,
`@vectorize` and the effect assertions — stack on one fn in any order; `@ffi` and
`@export` say what a declaration IS and take the slot alone. A stack
that contradicts itself (the same annotation twice, or `@unbounded`
with a contract that forbids allocation) is a check-time error at the
annotation. See `spec/verification.md` § Decorator stacks.

`effect NAME = { A, B };` optionally DEFINES a class as the union of
others. A composed class owns no bit of its own, so forbidding it
forbids every member, and a fn reaching a member carries it. Members
may be built-ins or other declared classes; a definition cycle is
rejected.

The built-in classes are `syscall`, `block`, `time`, `entropy`,
`env`, `ffi`, `publish`, `spawn`, `recursion`, `alloc`,
`secret_use` (GH #436 — a privileged operation over confined secret
material, carried by `std::secret`'s methods), and `stdio` (a write to
standard output or standard error; a sub-class of `syscall`, carried
with it by `println`, `print`, `eprintln`, `eprint` and every stdlib
leaf writing fd 1 or 2). **Every built-in name
is reserved**: `effect secret_use;` — or `effect syscall;` — is an
error, because the built-in wins at every use site and the
declaration would be a silent no-op.

`effect NAME;` is a top-level **declaration**, not an annotation:
it introduces a user effect class that `is:` / `none:` / `causes:`
then name like a built-in. `effect` is a **contextual keyword** —
recognized only at the start of a top-level item followed by an
identifier and `;`, so an existing `effect` binding is unaffected.
Declared classes are single-seed (see `spec/verification.md`).

Effect annotations stack with each other and with `@hot` /
`@budget(...)`; see `spec/verification.md` for what each class
means and where its truth comes from.

`group NAME = { … } [may_be_empty];` is a top-level **declaration**
of claim vocabulary — or, as a set difference, `group NAME = program
except { … };` / `group NAME = OTHER except { … };` (F.69, GH #2223:
the base's members less the exclusions, every exclusion a member of
the base) — `domain NAME = { … };` declares a closed index
domain for effect families (`effect knowledge(wing);`), and
`claims { … }` is a main-locus member holding named bundle-level
claims (GH #382). The claim verbs are `forbid reaches` (with `via`
/ `during` / `avoiding` modifiers), `only edges` (grant
enumeration), `bound` (path budgets over user classes, plus the
built-in `secret_use` — the one counted built-in with no `@budget`
spelling), `require subscribes|publishes` (existence),
`require sealed(all G)` and `require attributed(all C)` (GH #436 —
universals over the closed world rather than over a path), `require
listens(all G, loopback)` (F.69, GH #2227 — every listener a member
builds binds a constant loopback address), `forbid builds(G, T { f })`
(F.69, GH #2224 — no literal of `T` a body of the group reaches sets
`f`), `forbid flows(T.f, args(G))` (F.69, GH #2226 — no value derived
from `T.f` is passed to a member of `G`), `cover`,
and `count`. All introducers — `group`, `claims`,
`domain`, `forbid`, `reaches`, `builds`, `flows`, `args`, `via`, `may_be_empty`, `edges`,
`bound`, `require`, `sealed`, `listens`, `loopback`, `attributed`,
`all`, `cover`, `count`, `during`, `avoiding`, `seed`, `except`
— are **contextual keywords**, recognized in their positions only,
so existing identifiers with those names are unaffected. `except` is
live after a group declaration's base and after a group operand of a
claim form (`forbid reaches(program except { cli }, …)`, the
difference written inline), nowhere else.
`@budget(<user class> = N)` bounds calls to declared carriers of
the class. See `spec/verification.md § Claims` and
`spec/grammar.ebnf`.

F.69 (LN4): `principal` and `holds` (`principal operator holds
reviewer;`) and `runs_under` (`@runs_under(reviewer) locus L { … }`) are
contextual: `principal` is the declaration at top level when a name
follows it, `holds` only inside one, and `runs_under` only after `@` in a
locus's decorator position. See `spec/verification.md` § The transition
system.

F.69 (LN4): the temporal claims' words — `always`, `before`,
`concurrent`, `eventually`, `under`, `fair`, `decreases`, `conserves`,
`across`, `invariant`, `and`, `at`, the counts `published`, `pending`,
`delivered`, `sending`, `tokens`, `born`, `ran`, `ended`, and the events
`deliver` and `teardown` (beside `birth`, `publish` and `run`) — are
contextual, words of a claim form only (`require always(published(topic
Replies) <= delivered(topic Requests at server)) invariant …`). See
`spec/verification.md` § Claims.
