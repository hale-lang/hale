# AGENTS.md — Hale for agents writing `.hl` programs

You are writing programs in Hale. This file is the load-bearing
prompt: encoding first, then operational. Read it once before
you write any `.hl` code.

## The Design (recursive hypergraph)

Hale operationalizes **The Design** — a recursive hypergraph — at
the language substrate. Every rule about how Hale code is shaped
traces back here. Quote node / hyperedge / invariant IDs when
citing a rule (e.g. `H8`, `I4`).

```
%DESIGN v1

nodes:
  α   axiom                ; declared, irreducible
  Σ   system               ; α with 1→N decomposition
  Δ   dimension            ; projection of Σ's 1→N
  Π   perspective          ; choice of Δ
  K   capacity             ; bound on Σ
  D   displacement         ; K-full + new → drop-least
  ↑   failure-up           ; D insufficient → Σ.parent
  ⊥   root-as-boundary     ; recursion stops at horizon
  ∥   vertical-only        ; edges ⊆ {parent↔child}
  ⋈   multi-DAG-projection ; substrate-DAGs join via form

hyperedges:                              ; arity ≥ 2
  H1  unfold     (α, Σ, [α₁..αₙ])        ; α-as-Σ has children
  H2  recurse    (Σ, αᵢ)                 ; each child read-as-α
  H3  compose-Δ  (Δ₁, Δ₂) → Δ₃           ; ⊗-closed
  H4  observe    (Π, Δ)                  ; perspective picks Δ
  H5  depth-Δ    (Π, Δd)                 ; cross-depth Π IS a Δ
  H6  bound      (Σ, K)
  H7  displace   (Σ, K-full, new) → kept ; drop reveals priority
  H8  bubble     (Σ, ↑) → Σ.parent.on_fail
  H9  vertical   ∀ edge ∈ Σ-tree : edge ∈ ∥
  H10 lateral-Δ  compose-Δ is licit-lateral-at-Δ-layer only
  H11 root       (Σ.root, ⊥) = current-observable-horizon
  H12 DAG-join   (⋈, DAGᵢ) via form

invariants:
  I1 form         : portable across deployment substrates
  I2 params       : substrate-local
  I3 pyramid      : ∀ d ∈ depths(Σ-tree), ∃ stability-tuple_d
  I4 MS2          : ∀ q ∈ model, q ∈ exactly-one-Σ-tower
                    floating-q ⟹ modeling-error
  I5 form-content : form claims are perspective-invariant;
                    content reduction claims are perspective-conditioned
  ; I6 is reserved for the unit graph (GH #1076)
  I7 lower-reads  : lowering consumes rows, never derives them
  I8 dialect      : every dialect's graph is closed at a named horizon;
                    past it is a hole, never an assumption
  ; I7 holds for the tables lowering reads today; spec/registry.md's
  ; legacy rows name the residue (F.40 phase 2)

hale ≜ operationalization(DESIGN, substrate=language)
map:                                        ; ⊥ = where the construct's graph closes (I8)
  locus               ↔ Σ                                  ; ⊥ the entry's root
  type                ↔ Σ-proto (no lifecycle/flow)         ; ⊥ its declaration
  contract            ↔ Π@depth-edge                        ; ⊥ the contract's edge
  expose | consume    ↔ Π↑ | Π↓                             ; ⊥ the contract's edge
  capacity{pool,heap} ↔ K-tuple, slot-0 implicit Arena      ; ⊥ the locus
  on_failure          ↔ ↑                                   ; ⊥ the owner's root
  drain (cascade)     ↔ ∥ depth-first                       ; ⊥ the locus's subtree
  projection class    ↔ K-conditioned Π-resolution (rich|chunked|recognition) ; ⊥ the locus
  bus                 ↔ Δ-composed channel, ⋈ when bound to transport ; ⊥ the seed (a library seed closes nothing)
  closure-test        ↔ I3 local check at Σ                 ; ⊥ the locus
  interface I         ↔ Π over a locus's methods (structural) ; ⊥ the holder
  fallible(E)         ↔ value-channel Π↑ (orthogonal to ↑)  ; ⊥ the call
  @form(...)          ↔ K-discipline lowering, application-layer Σ ; ⊥ the locus (the slot's operation set)
  claims | constitution ↔ laws over the derived graph        ; ⊥ the adopting main
  placement | bindings ↔ a partition of Σ-instances, a labelling of ⋈ ; ⊥ main

hale.root: ⊥(language-graph) = DESIGN itself
```

## The locus axiom

Everything named and structural is a **locus** (Σ). If it has
lifecycle, contracts, bus participation, closures,
capacity slots, or projection class, it is a fully-grown
locus. If it is pure data — record, returnable by value, no
flow — it is a **type**, a locus still in proto-form. There is
no third primitive at the structural layer. By `I4` (MS2),
every named quantity must be assignable to exactly one locus
in one locus tower; floating quantities signal modeling error,
not framework gap.

## The pattern catalog

Seven shapes. Every well-written `.hl` program matches one. If
something doesn't fit, reconsider against the catalog before
inventing. (`spec/styleguide.md` is the unified guide — shapes,
correctness rules, hot-path speed rules, and the compiler's
enforcement ladder in one place; this section is the working
summary.)

1. **App locus** — outer encapsulation; one per app. PascalCase
   name; `params` from argv defaults; `run()` delegates to a
   free helper; `main()` reads argv and statement-instantiates
   the locus.
2. **Namespace locus** — empty (or config-only) `params { }`,
   methods only. The language's substitute for "module of
   functions" / "static class". Instantiate once, dispatch
   through it.
3. **Service locus** — full lifecycle (`birth → run → drain →
   dissolve`) for things that genuinely run over time. Sentinel
   params (e.g. `-1` for "not yet bound") let `dissolve` no-op
   on partially-constructed loci.
4. **Spawned child** — `let s = SomeLocus { ... };` defers
   dissolve to the enclosing fn's scope exit. The binding stays
   valid for method calls between construction and dissolve.
   Statement-position literals (`SomeLocus { };` with no `let`)
   fire-and-forget at the end of the statement.
   - **Accept'd flow child** (connection / per-request shape):
     a long-lived parent `accept(c: Conn)`s one child per
     connection; the child's `run()` IS its lifetime (a recv
     loop that returns on close). Declare `release(c: Conn)` on
     the parent to mark `Conn` a *flow* — then run-completion
     reclaims the child (its arena freed as the connection ends,
     not at parent dissolve). Or end it explicitly with
     `terminate;`. Without `release`/`terminate` an accept'd
     child is a *resident* and lives until the parent dissolves
     — on a daemon, forever (unbounded growth). See
     `spec/semantics.md § release(c)`.
5. **Data collection** — a `@form(vec)` / `@form(hashmap)` locus
   holding the storage, wrapped by a thin facade locus whose
   methods name the domain operations (`append` / `count` / `at`
   over `push` / `len` / `get`). Cell types must be unqualified
   in-seed structs; hashmap iteration is bucket-order (add a
   `seq` field for order) and has no delete (tombstone with a
   `present: Bool`). Fixed scalar `[T; N]` arrays are the
   zero-alloc alternative for fixed populations.
6. **Shape type** — `type Foo { a: Int; b: String; }`. Pure
   data, no flow. PascalCase, snake_case fields. Construct via
   struct literal.
7. **Free fn** — first-class seed member. Use when the operation
   has no flow and isn't naturally a method on an existing
   locus. When 3+ free fns form a coherent vocabulary, promote
   them to a namespace lotus (pattern 2).

**Composition patterns** (one layer up — how the shapes combine in
real services; full treatment in `docs/src/services/patterns.md`):

- **Three-locus gateway** — pinned reader → cooperative manager that
  `accept()`s → keyed per-entity children. The topic declares
  `keyed_by <field>` and each child subscribes `where key ==
  self.<field>` (scalar or String keys), so the bus delivers only
  that entity's traffic — never filter in the handler. The answer
  to "N dynamic keyed children with lifecycle"; the bus *is* the
  keyed routing table, so you never need a map of loci. Declare
  `release(c)` so children reclaim. For a FIXED worker fleet
  (parallelism, not per-entity state) use the replica variant
  instead: `pinned(..., replicas = K)` + `subscribe T as h where
  key == replica` — K shards, one subscribe line, K spelled once.
- **One owner, many askers** — when loci need ANSWERS from one owner
  of a resource (a connection, a file), serve its surface in process,
  `api::serve(S, intra_process::Rpc { }, as: "db", bound: N, on_full:
  wait)`, and give each asker `api::client(S, intra_process::Client {
  exposure: "db", timeout: 2s })`. Calls run one at a time per receiver,
  in order (no lock), inline when caller and owner share a thread; match
  every outcome (`Refusal` = did not run, `Lost` = may have run). A list
  of receivers (`receivers: { Conn: [self.a, self.b] }`) is a connection
  pool. Callers on `async_io` pools park; `hale check` refuses calls that
  could wait on each other. A topic tells; a surface asks. See
  `docs/src/services/requests.md`.
- **Demand-driven discovery** — a subscription triggers the
  `accept()`; topology grows from the data, zero hardcoded children.
- **Hot-path counters/gauges** — locus methods returning locus
  values are rejected (GH #18.6 "CQRS"). Migration: pre-allocate the
  counter/gauge loci as `params` at boot and mutate fields in place,
  or publish `MetricUpdate` to a single-writer collector. Never a
  method that returns a locus.
- **Publish-policy gate** — accumulate in place, publish behind a
  `tick()` with a time/volume trigger, so publish volume is bounded
  independently of input volume.
- **View lifetime** — `StringView` / `BytesView` / `*_span` results
  are valid only until the next recv/overwrite; `std::str::clone`
  out to persist. Stale access is now panic-guarded.

## What's NOT in the language

Filter these reflexes before they cost you time.

- **No `import` / `use` syntax for stdlib.** Stdlib is called
  inline through `std::*` paths (`std::io::fs::read_file(p)`).
  Cross-seed user libraries use `import "lib/x" as alias;`; an
  import list (`import "lib/x" as x { Row, f as g };`) spells
  those names bare in the seed and re-exports them to its
  importers (`<its alias>::Row`, the same declaration). No globs.
- **No visibility modifiers** (`pub`, `private`). Every
  top-level decl in a seed (one directory) is visible to every
  file in that seed. Decompose by concern, not visibility.
- **No in-file `module NAME { }` blocks** (F.57). A module is a
  directory, reached by `import`; within a seed, split code
  across files at the top level. `module` is an ordinary name.
- **No `async` / `await`.** Concurrency comes from loci + the
  bus + per-locus thread *placement* declared in `main`'s
  `placement { }` block (F.31): `placement { gateway:
  pinned(core = 1); metrics: cooperative(pool = io); }`.
  Placement is a deployment seam on `main` only — never on
  the locus declaration. Unspecified main-locus params default
  to `cooperative(pool = main)`.
- **No `trait` / `impl` blocks.** There's `interface I { ... }`
  with structural satisfaction — any locus whose method set is
  a superset satisfies `I`. No `impl I for L`.
- **A pluggable implementation is an interface-typed param.**
  `params { router: Router = RouterV1 { }; }` with `interface
  Router { fn route(code: Int) -> Int; }`; a construction
  substitutes another (`Gateway { router: RouterV2 { } }`), and
  the holder owns it. Where the implementation's own type
  matters (its fields, a method the interface lacks), make the
  holder generic: `locus Gateway<R> { params { router: R; } }`.
  There are no perspectives (`perspective`, `serves`,
  `reperspective` are refused, F.55) and no live swap of a
  running implementation.
- **No locus modes.** `mode bulk|harmonic|resolution` is refused
  (F.61): write the `fn` it compiled as (`fn bulk(...)`).
- **No parametric collection types** — no `Vec<T>` / `Map<K,V>`
  / `Option<T>` / `Result<T,E>`. Use `@form(vec)` /
  `@form(hashmap)` / `@form(ring_buffer)` on a locus. Errors
  flow through `fallible(E)` with required addressing at the
  call site.
- **No closures-as-values.** Function pointers exist (typed
  `fn(T) -> U`); inline closure-with-capture does not.
  Reconstruct context in the callee or route through the bus.
- **Builtins are not methods.** `len(s)`, `to_string(n)` — not
  `s.len()`. A locus's methods use `obj.method()` normally; a record
  type has none.
- **A `String` slices by byte offset**, clamped: `s[lo..hi]`,
  `s[lo..]` (to the end), `s[..hi]` (from the start). Write
  `line[(at + 1)..]`, not `line[(at + 1)..len(line)]`. There is no
  `s[i]` and no `for c in s`: both are refused (a byte, or a
  character?). Slice `s[i..(i + 1)]` or read `std::str::byte_at`,
  and compare the byte with a byte literal, never a bare number:
  `b'/'` is the `Int` 47 (`std::str::byte_at(v, i) == b'/'`, an arm
  `b'a' | b'A' -> …`).
- **Take a text apart with a `for` source**, never a `while
  len(rest) > 0 { … rest = rest[(sp + 1)..]; }` loop, which copies
  the rest every turn (quadratic): `for part in std::str::split(s,
  ",") { … }` (empty parts kept), `for line in std::str::lines(s)`
  (CRLF stripped, no final empty line), `for w in
  std::str::words(s)` (ASCII-whitespace runs, no empties). One pass,
  each part a `String`, `break`/`continue` work, pure. Each also
  starts an element chain, the same one pass (spelled on the string
  too: `for line in s.lines()`, `s.words().count()`):
  `std::str::words(s).filter(len(it) > 2).count()`,
  `std::str::lines(s).find(std::str::starts_with(it, "#")) or ""`.
  They are not values: to keep the parts,
  `std::str::split(s, sep).into(v)` or `std::str::split_into(s, sep,
  v)` into a `@form(vec)`. For any other scan, `std::str::bytes_view`
  once and walk it by index.
- **No printf-style format strings.** `println(a, b, c)`
  concatenates its args. F-strings `f"hello {name}"` interpolate.
- **String operations are `std::str` functions, callable on the
  string**: `s.trim()` is `std::str::trim(s)`, and calls chain,
  `raw.trim().lower()`; the same holds for `Bytes` and `std::bytes`
  (`b.at(0)`). Only `std::str` / `std::bytes` fns that take the value
  first are called this way, never your own fns. Split and strip with them,
  not with offsets: `let (k, v) = std::str::cut(line, "=") or { … };`
  splits once (`cut_last` at the last `sep`); `trim_prefix(s, "v")` /
  `trim_suffix` drop an affix if present; `trim_start` / `trim_end`,
  `last_index_of`, `eq_ignore_case` (ASCII) and `parse_bool` round it
  out. `contains`, `starts_with` and `ends_with` are also bare.
- **A `bounded[T; N]` list's operations are its methods**:
  `msg.tags.push("x") or raise;`, `tags.at(i) or ""`, `tags.set(i, x) or
  raise;`, `tags.count()`, `tags.clear()`, `tags.truncate(n)`. The free
  spelling (`push(tags, x)`, `count(tags)`) is refused, naming the method.
  Writing a local list needs `let mut`; a call's result is read, never
  written (`names().count()`, not `names().push(x)`).
- **Embedded program text, SQL or JSON is a block string**: `"""`
  ending its line, the raw text, `"""` on a line of its own; the
  closing line's indent is stripped and nothing is escaped
  (`spec/tokens.md` § Block strings). A one-line regex or path is a
  raw string, `r"\d+"` (`r#"…"#` when it holds a `"`).
- **No `return` inside `birth` / `run` / `dissolve` bodies.**
  Factor short-circuit logic into helper free fns.
- **`fallible(E)` is rejected on substrate-facing surfaces:**
  lifecycle methods (`birth` / `run` / `dissolve`),
  closure-assertion bodies, and bus-subscribed handlers. Those have no caller
  frame to address the error channel, so a `fallible(E)`
  declaration would describe a contract that can't be
  satisfied. User-declared `fn` members on a locus and free
  fns DO carry `fallible(E)` — they have a real caller. The
  narrowed two-channel rule (2026-05-25) keeps `↑` and `fallible`
  separate at the substrate boundary; everywhere else they
  compose. See `spec/semantics.md § fallible-on-locus`.
- **No `panic(msg)` / `assert(cond)`.** Failure is structural,
  routed through closure-tests + `on_failure` (the `↑` channel)
  or value-level via `fallible(E)`.

## Operational rules

- File extension `.hl`. ASCII-only outside string literals and
  comments. Statements end with `;`. Newlines are not
  terminators.
- `let x = 1;` is immutable; `let mut x = 1;` is reassignable.
- Integers: `Int` is signed 64-bit and wraps on overflow. `U64` is
  unsigned 64-bit (hashes, counters past 2^63, `uint64` IDs): an
  integer literal is a `U64` where its place is one (`let n: U64 = 7;`,
  `x + 1`), and its overflow or division by zero stops the process
  (`U64::wrapping_*` wrap, `U64::checked_*` fail into an `or`). It never
  mixes with `Int`: `U64::from_int(n)`, `U64::to_int(x) or ...`.
  `I32`/`U32`/`I16`/`U16`/`I8`/`U8` are stored at their width (a
  `bounded[U8; 1024]` is 1024 bytes) and checked the same way. They
  widen implicitly where nothing is lost (`let n: Int = b;`, `U8` into
  `U32`), never at an operator (`a + b` of a `U8` and a `U32` is
  refused: `U32(a)`), and narrow with an `or`: `U8(n) or clamp`. A unit
  type may count one (`quantity U64 in wei`, `distinct U64`, `U64 {
  range: 1..65536; }`) and has its arithmetic (spec/units.md § The base).
  Immutable covers the value too: a field or element write through a
  `let` (`p.x = 9;`, `xs[0] = 7;`) needs `let mut p` / `let mut xs`;
  without it the write is an error.
- Bare struct/locus literals at statement position run
  birth-through-dissolve immediately. `let`-bound literals defer
  dissolve to the binding's scope exit.
- Bus send: `Foo <- payload;`. Subscribe is declarative
  (`subscribe Foo as handler;`). Subscribers must be born
  before publishers fire — instantiate them first in `main`.
- `self` is valid only inside lifecycle / mode / closure / `fn`
  member bodies of a locus.
- Build a directory: `hale build mydir/` bundles every `.hl`
  in the directory as one program; binary lands at
  `mydir/mydir`. Inside one seed, top-level scope is shared and
  resolution is order-free.
- Don't edit `crates/`. That's compiler territory. If a
  primitive you need is missing, work within the existing
  surface; don't reach into the compiler.

## Naming

- Locus, type, interface: `PascalCase`.
- Method, field, param, free fn: `snake_case`.
- Constant: `SCREAMING_SNAKE_CASE`.
- Bus subject (literal form): dot-separated lowercase
  (`log.app.db`). Topic name (preferred form): PascalCase
  identifier.

## Reading errors

Diagnostics cite the rule that fired. Read verbatim. Common
surprises:

- Bus subscriber declared after publisher fired → instantiate
  subscribers first.
- Process boots, then idles — a handler "never fires", a socket
  "never opened" → check params order. An inline-on-main child
  whose `run()` never returns blocks every LATER param from being
  born (its `birth()` never runs). Declare the keep-alive child
  last, or place it `pinned` / on a non-`main` pool. `hale check`
  warns on the provable shape.
- Topic ref used as expression value → topics aren't values;
  they address bus channels only.
- `self` outside a method body → you're in a free fn or top
  level; no enclosing Σ.
- Lifecycle / mode / closure-assertion / bus-handler method
  declared `fallible(E)` → the substrate orchestrates these,
  so the error channel has no caller to address. Drop the
  `fallible(E)` and route failure through `↑` (closure-test
  + `on_failure`), OR factor the body into a user-declared
  `fn` member that the lifecycle method calls with `or` to
  bridge the channels.
- "Error not addressed" on a `fallible` call → add `or raise` /
  `or default` / `or handler(err)`.

## The loop: the compiler is the oracle

Write, then ask the compiler. Don't reason your way to certainty about
a rule — `hale check` will tell you in under a second, and its
diagnostics name the rule and usually the fix.

```sh
hale check <file-or-dir>     # the oracle: accepts, or says exactly why (a dir = the whole seed)
hale build <dir>             # compile to a binary
hale run <file-or-dir>       # compile + exec
hale test <dir>              # run *_test.hl files
hale fmt <path>              # canonical form; zero config
hale verify <dir>            # like check, but ANY finding fails (CI gate)
hale doc --stdlib            # every stdlib fn, signature + effect classes
hale doc --sigs <dir>        # a seed's or vendored package's signatures, no prose
```

Iterate against `hale check` until it prints `ok: N file(s)
typechecked`. A rejected program is not a setback; it is the fastest
feedback in the toolchain.

**Keep a `FRICTION.md`** in the project. When you hit a wall, append
what you learned — the cause and the working shape — and read it
before the next task. Large Hale systems stay buildable by agents
because that file exists, not because anyone remembers.

When something genuinely doesn't fit the patterns above, log it as
friction rather than coding around it. Foreign shapes (TOML-in-a-locus,
fluent builders, singletons, decorators) are the usual sign you're
fighting the language instead of using it.

## First step

1. Skim `spec/styleguide.md` if you haven't (the seven patterns
   above are condensed from it — its §1 memory model and §4
   speed rules are the parts most sessions under-read).
2. Pick the smallest target. State it out loud: app name,
   stdlib paths you'll need, what you're not sure about.
3. Read 2-3 programs close to your target shape. The richest
   in-tree sources are in
   `crates/hale-codegen/tests/fixtures/examples/` (small
   per-feature anchors, numbered — the broadest acceptance
   surface).
4. Write the smallest program that gets one thing working.
   `hale run <file-or-dir>` for fast feedback; `hale build`
   for the native binary, tuned to this machine's CPU
   (`--target-cpu portable` for one you ship, such as an image).
5. Iterate. Before you finish, run `hale fmt <file-or-dir>` —
   canonical form is tool-defined (zero config), so your diff
   touches only the lines you actually changed. Never
   hand-align columns; fmt collapses them, and breaks a line
   wider than 100 columns by its shape.

## Hot-path memory patterns

Before writing code that runs many times per second (per-frame
handlers, tight loops, bus dispatch hot paths), read
[`spec/styleguide.md`](./spec/styleguide.md) §1 "The memory model
in one page" and §4 "Speed rules" (which absorbed the old
`agents/memory-patterns.md`). They catalog which assignment /
return / lookup shapes the substrate makes allocation-free
automatically and which require care from the author. The arena
allocator doesn't free per-allocation, so patterns that look
innocent at the call site can leak into a locus's lifetime arena
— but the substrate closes more of those shapes than you'd
expect, and the "What's already free" list preempts overcautious
code. The compiler backs the rules with a layered enforcement
ladder (default warnings → `@hot` → `@budget` → `@effects`); see
styleguide §5. `@effects(none: {…})` — with the `@no_block` /
`@no_syscall` / `@deterministic` / `@no_publish` / `@no_spawn` /
`@no_ffi` / `@no_recursion` shorthands — asserts what a fn may
*reach*, checked transitively with the offending call chain in
the diagnostic. And a handler on a `where async_io` locus is
checked for blocking calls with no annotation at all: the
placement is the contract.

Reach for `@vectorize` on a numeric kernel fn whose loop must stay
vectorized (a sum, a dot product, an element-wise map over a
`bounded` or an array): the build fails at the loop, with LLVM's
reason, when it stops vectorizing on the target you build for. Keep
the kernel's loop free of calls with effects, allocations and early
exits (the check refuses those), and remember a `Float` sum
vectorizes on aarch64 but not x86-64. A checked sum of `U32`, `I16`,
… over a `bounded` (`.map(it * 3).sum(U32(0))`) vectorizes: it is summed
wide and its overflow reported when the loop ends. It is not checked in dev builds
or `hale test` (O1).

## Binding an external C library

Hale binds to non-stdlib C libraries (raylib, sqlite, curl, ...)
via user-extensible `@ffi("c")` declarations — no stdlib
expansion or compiler change needed. If you're writing a binding
library (typically landing in pond), read
[`agents/binding-packages.md`](./agents/binding-packages.md) for
the recommended file layout, the wrap-vs-leave-bare conventions,
the C-glue skeleton, and the testing pattern. The substrate
contract for the FFI surface itself is in
[`spec/ffi.md`](./spec/ffi.md).

## Inline structural failure

For "catch a value error in a locus method and shut this locus
down," use the four-piece pattern. Spec reference:
`spec/design-rationale.md` § F.27.

- **`closure NAME { captures: f1, f2; epoch inline; }`** —
  assertion-less closure shape that fires only via explicit
  `violate`. Snapshots the listed fields into the violation
  payload.
- **`violate NAME;` / `violate NAME with expr;`** —
  statement-level, divergent (`Never` type, same shape as
  `fail` in fallible fns and `bubble` in `on_failure`).
  Valid only inside a locus member fn; resolves NAME against
  the current locus's `epoch inline` closures.
- **Error-check fn pattern** — a locus member fn with
  signature `fn(ErrType) -> SuccessType`, used as
  `or self.handler(err)` at fallible call sites. Body either
  returns the substitute value or `violate`s. The bridge
  between the value channel and the structural channel.
- **`self.draining`** — synthetic Bool field on every locus,
  readable inside method bodies. True from the moment
  `violate` (or any drain trigger) fires until dissolve
  completes. Useful for "don't publish further after we
  decided to wind down." You need not read it for a clean
  stop: on SIGTERM / SIGINT the runtime ends every `run()`
  loop that does not read it between iterations, wakes every
  wait, runs the hooks and exits 0. Reading it in `run()`
  takes the drain into your own hands (`while
  !self.draining { … }`, then flush); `hale check` warns at a
  loop of such a `run()` it cannot see stop on it.

The canonical pattern for "catch error and shut this locus
down" is a closure declaration + a member fn + one `violate`
statement. Don't reach for a `should_exit: Bool` flag plus a
`while !should_exit { yield; }` loop — the primitives above
are the supported form.

## Other contracts worth knowing

Beyond the effect assertions above, all opt-in:

- `@phase_effects(birth: {alloc}, run: {})` on a **locus** — what each
  lifecycle phase may do. `{}` forbids everything; a phase you don't
  mention is unconstrained. That one line is "no dynamic memory after
  initialization".
- `@sealed` on a **locus** — its `params` are readable and writable
  only from inside its own methods. Others may still CALL it; they may
  not touch its state. Loci are otherwise NOT field-encapsulated
  (`self.child.key` typechecks), so this is the confinement primitive
  secrets rest on. Opt-in. `hale check --sealable` reports which loci
  could take it today and what it would cost.
- `@secret name: T` on a **parameter** — a LINT. It flags a secret
  reaching a publish or log in the same body; it follows no calls and
  tracks no aliases, so it is not a containment proof.
  `hale check --strict-secret` widens the walk and reports
  `uncertified` where it cannot follow. For a guarantee, confine with
  `@sealed` and claim over an effect class.
- `@supervised` on a **locus** — every locus in its subtree must have a
  failure policy in scope.
- `@unbounded` on a fn or hook — acknowledges an intentional
  accumulation and silences the unbounded-allocation advisory; the
  growth is not yet understood. `@bounded_by(<name>)` silences the same
  and names the input that bounds it (`@bounded_by(record)`,
  `@bounded_by(open_requests)`); prefer it when you know. One or the
  other, not both.
- `@form(lru_cache)` joins `vec` / `hashmap` / `ring_buffer` as a
  cap-bounded collection shape; `remove(k)` takes an entry out, and an
  `fn on_evict(k, v)` on the locus runs for each entry it evicts.
- `@form(heap)` is the priority queue: `capacity { heap jobs of Job
  ordered_by min priority; }` (or `max`), with `push`, `pop`, `peek`,
  `len`, `is_empty`, `clear`. A `@form(vec)` also has `clear()` and
  `truncate(n)` for a scratch list reused per message.

## Architecture as law (claims, constitutions, fleets)

A `main locus` may carry a `claims { }` block: named sentences over
the assembled program graph, checked by `hale check` as ERRORS, zero
runtime cost. Groups are checked vocabulary (misspelling = error;
empty group = error unless `may_be_empty`).

```hale
group workers = { delta::* };
main locus App {
    claims {
        isolated:    forbid reaches(workers, gamma_wing);
        consumed:    require subscribes(some workers, topic t::Tasks);
        one_writer:  count publishers(topic t::Tasks) == 1;
    }
}
```

When a claim fails, the compiler returns a WITNESS — the exact path,
in your spelling. Treat it as the next task: remove the edge, route
through a gate, or change the law (a categorically different edit).
Unknown means violation: an unresolvable call on a forbidden path
refuses certification rather than counting as nothing.

Two verbs quantify over the whole closed world rather than a path:

```hale
claims {
    confined:   require sealed(all vaults);
    attributed: require attributed(all syscall);
}
```

`require sealed(all G)` — every locus in `G` is `@sealed`, so an
unsealed member is a build error. `require attributed(all C)` — every
fn that DIRECTLY performs built-in class `C` carries a user-declared
class, so every boundary crossing names a purpose. That is orthogonal
to `forbid reaches(app, effects(syscall)) avoiding gate`, which
constrains WHERE the crossing happens and says nothing about what it
is for. Neither implies the other.

**Secrets** are the worked case, and they need no new analysis:
confine the material to a `@sealed` locus that loads it in `birth`,
classify the one privileged method, state the law.

```hale
@sealed locus Signer {
    params { key: Bytes; }
    @effects(is: { secret_use })
    fn sign(m: Bytes) -> Signature { … }
}

claims {
    no_plugin_secrets: forbid reaches(plugins, effects(secret_use));
    one_op_per_request: bound secret_use <= 1 on paths from handlers;
}
```

`secret_use` is a compiler built-in; every built-in effect name is
reserved, so `effect secret_use;` is an error. `std::secret::Signer`
and `Credential` ship this shape: they take the NAME of a source
(`env_var:` / `key_file:`), never the bytes, so no line of your code
holds the material. That is CONFINEMENT, not information flow — a
value derived from the key is not tracked.

Shared law goes in a `constitution NAME { … }` (top level), adopted
per entrypoint with `adopt NAME;` inside `claims { }`. Composition
is union only — a stricter rule is a second named claim; weakening
is unexpressible. `[environments]` in `hale.toml` binds constitutions
per deployment target; `hale check --matrix` proves every
(entrypoint × environment) pair.

Multi-binary law lives one tier up: `hale check <app>
--dump-topology=<f.json>` emits a byte-reproducible artifact per
application; a fleet seed's `fleet locus NAME { params placement
bindings claims }` names deployed INSTANCES (other seeds' mains), their
default hosts, the topics that wire them and the law across them;
`hale fleet check <seed>` derives the routes, composes the artifacts
and proves cross-binary claims. Only a fleet's binding creates a fleet
edge — matching topic declarations alone connect nothing. `hale fleet
sign/keygen` + `[fleet_trust]` pin the rows a deployment admits
(strict when declared); `hale deploy render <seed> --placement <file>`
renders one description per host; `hale fleet export` writes the rows
as the old plan JSON, which nothing reads.

## Enum names

Never hand-write an enum's name or parse function. For every enum `E`
the compiler writes `E::name(v) -> String`, `E::parse(s) -> E
fallible(ParseError)` (`kind: "unknown_variant"`), `E::variants` (a
value, `[E; N]` in declaration order, no parentheses) and `E::index(v)
-> Int`:

```hale
type Lifecycle = enum { Active, Archived };
let l = Lifecycle::parse(row_status) or Lifecycle::Active;
```

The name is the variant's one external name, the same one the JSON
codecs use: its `json:` tag's key, else its enum's `@wire_case(snake |
screaming_snake | kebab | lower)` spelling, else the declared name. So
declare variants in the style guide's case and put `@wire_case(snake)` on
the enum when the wire wants `in_progress`. With a catch-all
(``Other(String) `json:",other"` ``) `parse` cannot fail. `parse` and
`variants` need payload-free variants and are refused on an enum with
payloads; `name` and `index` ignore payloads. `println` still renders
`Lifecycle::Archived`.

## How a value reads: `@display`

Never write a `fn describe(x: T) -> String` that callers must remember
to use, and never hand-format a record at every print site. Declare the
text on the type, and every `println`, `to_string`, `String + x` and
f-string uses it:

```hale
@display("${dollars}.{cents:0>2} {currency}")
type Money { dollars: Int; cents: Int; currency: String; }

type Side = enum { @display("buy") Buy, @display("other: {0}") Other(String) };
```

- A template has holes for fields (`{cents:0>2}`, with f-string specs) or,
  on a variant, its payload positions (`{0}`). It holds no expressions.
- `@display` goes only on a record that is already printable (no `Bytes`
  field), or before an enum's variant. It is refused on an enum as a whole,
  a set, a generic type and a locus.
- `{x:?}` prints the structural form `Money { dollars: 12, … }`, past every
  template; use it in logs of internals.
- `T::display(v)` is the rendering as a function you can pass.

## Matching

`match` is an expression as well as a statement, so it can produce a
value directly rather than through a mutable temporary:

```hale
let label = match code {
    200 -> "ok",
    404 -> "missing",
    _   -> "other",
};
```

Arms use `->`, not `=>`.

Arms may be blocks. `_` is the catch-all and is required when the
arms don't cover the domain.

Match on a `String` with string-literal patterns, and put several
patterns on one arm with `|`. Prefer this to a ladder of
`if s == "lit"` tests: it names the subject once and has one
catch-all.

```hale
return match verb {
    "assign" | "unassign" -> verb + " <name>",
    "close" -> "close <name>",
    _ -> "unknown verb",
};

return match e {
    CtlError::Invalid(p) | CtlError::NotFound(p) -> p,
    CtlError::NotReady(h) -> f"not ready: {h}",
};
```

Against a value whose type is an enum, a pattern may name the
variant with a leading dot: `.Invalid(p)` is `CtlError::Invalid(p)`
when `e` is a `CtlError`. It works in every pattern position (arms,
alternatives, `if let`, `let … else`), never as an expression, and is
refused against anything that is not an enum (a set's member is still
`Book(b)`):

```hale
return match e {
    .Invalid(p) | .NotFound(p) -> p,
    .NotReady(h) -> f"not ready: {h}",
};
```

Every alternative binds the same names at the same types; a guard
(`p1 | p2 if cond -> …`) covers the whole arm; exhaustiveness counts
each alternative. `|` is top level only: `E::A(1 | 2)` is refused,
write `E::A(1) | E::A(2)`. `hale check --warn-string-match` (or `hale
verify --warn-string-match`) flags three
or more `if x == "lit"` tests in a row on one string.

When one pattern is the question, use `if let` (an expression with an
`else`, its names scoped to the first block) or `let … else` (the names
bound after it; the `else` block must leave with `return`, `fail`,
`break` or `continue`, and a call such as `std::process::exit` does not
count):

```hale
if let Side::Other(raw) = side { self.note_unknown(raw); }

let Outcome::Result(index) = self.head.index(ask) else {
    return RecordIndex { why: "the head refused the read" };
};
```

A plain `let` of a pattern that can fail to match (`let E::A(x) = e;`)
is refused with "add `else { … }`". There is no `Option`; this is the
enum form of `or { return …; }`.

## Hard gotchas (codegen-v0 limits — don't fight these)

These are the ones that bite on a first attempt. Each is a real
restriction, not a style preference.

- **CQRS / no-locus-return.** A `fn` member of a locus may NOT return
  a user-declared locus type — `fn get() -> SomeLocus` is rejected.
  Use parent-child + contract, a bus topic, or delegation. **Free fns
  CAN return loci** (constructors like `std::io::file::open`), which
  is why factories are free fns rather than methods.
- **Strict field access.** A typo'd field (`self.greting`) is a hard
  error, not a silent unknown. Fix the name.
- **Empty `if` bodies parse-fail.** Put a `// note` inside, or invert
  the condition.
- **Fn-pointer callbacks can't capture** surrounding state. Route
  state through the bus, reconstruct it inside, or use a locus method
  with its own `self`.
- **`hale run` rejects qualified-name struct/locus literals**
  (`std::http::Request { }`). Use `hale build` and run the binary for
  programs using path-qualified stdlib types.
- **No `panic` / `assert`.** Failure is structural (`violate`) or
  value-level (`fallible`); see above.

## Pointers

- Spec (canonical contract): `spec/`. Start with
  `spec/styleguide.md`, then `spec/semantics.md`, then
  `spec/grammar.ebnf`.
- Stdlib surface: `spec/stdlib.md`.
- Form library (`@form(vec)`, `@form(hashmap)`,
  `@form(ring_buffer)`, `@form(lru_cache)`, `@form(heap)`):
  `spec/forms.md`.
- Memory / capacity slots / projection classes:
  `spec/memory.md`.
- Per-feature anchor programs (in-tree):
  `crates/hale-codegen/tests/fixtures/examples/`.
- Contrib libraries — protocols / parsers / shapes that don't
  belong in stdlib but are too useful to rewrite per-project:
  <https://github.com/hale-lang/pond>. Vendor via
  `hale.toml` → `hale fetch`; import as
  `import "vendor/pond/<lib>" as <alias>;`.
- Pairing with a person on a habitat (not writing `.hl`):
  [`agents/operator.md`](./agents/operator.md).
- Sibling repos: <https://github.com/hale-lang/examples>,
  <https://github.com/hale-lang/bench>.

---

**Hale** is the language. **lotus** is the runtime substrate.
C-runtime symbols stay `lotus_*` by design.
