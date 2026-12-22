# Testing pipeline

The testing pipeline is part of the language toolchain, not an
add-on. `hale test` ships in the same binary as `hale build`.
Test infrastructure exists from day 1 because the language's
discipline (closure tests, `k_max` accounting, projection-class
invariants) needs
testing infrastructure to be enforced.

`hale test` (Layer 1 + Layer 2), `hale bench` (Layer 3
single-language), `hale fmt`, and `hale doc` all ship in the CLI
today (`lex` / `parse` / `check` / `run` / `build` / `test` /
`bench` / `verify` / `fmt` / `doc` / `fetch` / `lsp` /
`mcp`). Only
`hale bench -compare` remains design-only below. `hale verify`
runs `check`'s exact analysis surface but GATES: any finding —
advisory or error — exits 1, making it the CI discipline gate
(where `check` stays the fast advisory oracle: warnings print,
only errors fail).

## Three layers of correctness

Hale testing distinguishes three layers, each with its own
tooling:

### Layer 1 — Language correctness

*Does this program parse, typecheck, and have the meaning the
language spec says it should?*

- **Parser tests.** Given source, the parser produces the
  expected AST (or rejects with the expected error). Stored as
  `.hl` files paired with `.expected.json` (or similar) AST
  dumps. Driven by the grammar in `spec/grammar.ebnf`.
- **Typechecker tests.** Given a program, the typechecker
  accepts or rejects with the expected diagnostic. Same shape
  as parser tests.
- **Operational-semantics tests.** Given a program and inputs,
  the program produces the expected output. Driven by the
  operational semantics document (yet to be written).

These run as part of `hale test` and as part of compiler CI.
A compiler regression should be caught here.

### Layer 2 — Mathematical / framework correctness

*Does the framework's discipline hold for this program?*

The language's job is not just "compile the source" — it's
"refuse to compile a program that violates framework discipline."
The framework's commitments need test infrastructure:

- **`k_max` accounting.** Code generation tests check the fractional
  value and changes after a parameter write. Run `lake build` in
  `lean/HaleCore` for the exact [budget rule](./types.md#k_max-as-a-typing-rule).
  Its controls include a zero charge, invalid weights and a weakened
  transition guard that breaks the count certificate. The rule does
  not enforce a limit at `accept`.
- **Closure-test existence.** For every `closure name { ... }`
  block, the compiler verifies the cycle exists (both sides of
  `~~` reference defined values within the same scope). Tests
  assert the compiler rejects cycles that don't close.
- **Projection-class invariants.** A locus declared `projection
  rich` cannot be instantiated with N > rich's bound; etc.
  Tests assert mismatches are rejected.
- **Substrate-derivation discipline.** When a value carries
  anchor metadata, anchor-self-consistent uses are flagged.
  Tests assert anchor-self-consistency triggers a warning or
  error per declared policy.
- **Vertical-only flow.** Lateral references between sibling
  loci are compile-time rejected. Tests assert the compiler
  rejects sibling-to-sibling access.

The program tests are written in Hale itself. The standard library
provides `assert(...)`, `assert_rejects(...)`, `assert_closure(...)`
and similar primitives. Test programs are valid Hale programs;
the framework discipline applies to them too.

### Layer 3 — Performance

*Does this program meet its declared performance envelope?
And how does it compare to equivalent implementations in other
languages?*

#### Single-language benchmarks

A benchmark is a function annotated with `bench` (TBD: grammar
extension, or stdlib function with a magic name like Go's
`Benchmark*`). The runner invokes it for a measured number of
iterations; reports time-per-op, allocations-per-op, memory
high-water.

```
fn bench_hello() {
    Hello { };
}
```

**`hale bench` (shipped).** A `*_bench.hl` file declares benchmarks
as free fns named `bench_<name>`, and no `main` (the runner appends
its own driver). A bench runs in batches whose size grows ×10 from 1
until a batch takes at least 100 ms (or reaches 10⁸ calls); the last
batch gives ns/op and allocs/op (`std::diag::heap_alloc_count`).

A bench's **setup** is the free fn `setup_<name>`, run before each
batch, outside the batch's timing and its allocation count:

- `fn setup_<name>() -> T` with `fn bench_<name>(f: T)`: the setup
  makes the fixture, and every call of the batch is handed it, so the
  fixture's construction is not part of ns/op. The fixture is
  reclaimed when the batch ends; a bench that changes it sees its own
  changes for the rest of that batch.
- `fn setup_<name>()` (no result) with a parameterless
  `fn bench_<name>()`: run for its effect (a file written, a table
  filled) before each batch.

A bench with a parameter and no setup, a setup that returns a fixture
no bench takes, one that returns nothing to a bench that takes a
parameter, and a setup with a parameter are refused, naming the fn to
declare. A `bench_*` fn with two or more parameters is not a bench.

```
type Table { keys: String; n: Int; }

fn setup_lookup() -> Table {
    let mut keys = "";
    let mut i = 0;
    while i < 1000 { keys = keys + f"k{i},"; i = i + 1; }
    return Table { keys: keys, n: 1000 };
}

fn bench_lookup(t: Table) {
    if !std::str::contains(t.keys, "k999,") { std::process::exit(1); }
}
```

Output is JSON-serializable for CI consumption. Baselines are
checkpointed in version control; regressions produce a diff
the developer must explicitly accept.

#### Comparative benchmarks (Hale vs. other languages)

These are **internal development tools**, not published results.
Their purpose is to give the team visibility into the language's
performance shape as it evolves — to catch regressions, validate
that framework-discipline overhead is in the expected range, and
spot when a design choice is costing us order-of-magnitude
throughput.

A benchmark file declares its equivalent in another language as
a sibling:

```
// bench_message_passing_test.hl
//
// @external_equivalents:
//   - lang: go
//     path: ./equivalents/message_passing.go
//   - lang: rust
//     path: ./equivalents/message_passing.rs
```

The runner builds and runs each; reports a comparison table.
The author writes the equivalent however they think is fair for
the comparison they want — there is no "fairness review,"
because nothing is being published. The numbers are useful to
us; they don't need to be defensible to outsiders.

Useful comparative-perf categories for internal use:

- **Coordination-overhead.** Many-message-passing scenarios
  vs. Erlang / Go.
- **Region-allocation throughput.** Allocation / deallocation
  rate vs. GC'd languages.
- **Closure-test overhead.** Same program with closure tests
  on / off — measures the cost of the framework discipline.

Comparative results are not gatekept; any branch can produce
them and stash them in `bench-results/` (gitignored). A regression
in hale-vs-X ratio is a developer signal, not a CI gate.

#### Performance regressions in CI

Every benchmark has a stored baseline (numerical envelope, not
a fixed value — a tolerance band). The runner asserts current
runtime is within band. Bands tighten over time as the compiler
improves; widening a band is an explicit, reviewed action.

## Test file layout

```
project/
├── src/
│   └── *.hl            // production source
└── tests/
    ├── unit/
    │   └── *_test.hl   // unit tests, by module
    ├── integration/
    │   └── *_test.hl   // multi-locus integration tests
    ├── bench/
    │   └── *_bench.hl  // benchmarks
    └── equivalents/    // external-language equivalents for
        ├── go/         // comparative benchmarks
        ├── rust/
        └── erlang/
```

Or, alternatively, Go-style: `*_test.hl` lives next to the
source it tests. Both layouts are supported; the runner finds
tests by suffix (`_test.hl`) regardless of location. Each test file is
a program of its own (the file and what its imports reach), never a
member of the seed of the directory it sits in (`spec/projects.md` §
Seeds): a test beside its program reaches that program by an import,
like a test in `tests/` does.

## Toolchain commands

| Command | Purpose |
|---|---|
| `hale build` | Compile source → executable / library |
| `hale check` | Static checks: parse, typecheck, framework discipline |
| `hale test` | Run all `*_test.hl` files in the project |
| `hale test -run pattern` | Run matching tests only |
| | (`hale test` applies the same `hale.toml [ffi]` csrc/link pickup as `hale build`, so tests importing FFI-bearing libs link — 2026-07-18) |
| `hale bench` | Run all `*_bench.hl` files (see below) |
| `hale bench -compare` *(planned)* | Build and run external equivalents alongside |
| `hale verify` | Layer-2 discipline gate: `check`'s full analysis, ANY finding fails (no execution) |
| `hale fmt` | Canonical formatter (Go-style: zero config; see below) |
| `hale doc` | API reference from `///` doc comments (Markdown / `--json`, or a signature outline with `--sigs`; see below) |
| `hale describe <endpoint \| file>` | A served exposure's description (GH #1417, `spec/api.md` § The description): members, streams, schemas, the caller and the roles it holds; an endpoint is a socket path, `http://host:port` (the caller named by `--token`) or `ws://host:port` (a hub), and the document is the bytes the exposure serves; from a program it is `hale check --api` (the inventory, or one exposure for `--exposure NAME --caller P`) |
| `hale call <endpoint> <member> [json]` | Read the description, call one member naming its digest, print the response; a handler error or a refusal on stderr with exit 1, `--receipt` for the answer as the exposure wrote it |
| `hale watch <ws://hub> <topic>` | Subscribe to a stream of a hub; one JSON line per frame (`subscribed`, `event` with its `seq`) |
| `hale admin <endpoint> [--port n]` | A local page over the description, every action one request to the endpoint |
| `hale mcp --app <endpoint>` | A served exposure as an MCP server: the members the caller may call as tools; an `mcp://host:port` endpoint (an `mcp::Rpc` listener) is forwarded |

`hale test` runs Layer 1 + Layer 2 today; `hale bench` runs
Layer 3's single-language half.

`hale test` builds every test binary into one **private per-run
scratch directory** — a fresh directory under the temp directory,
mode 0700, created so that a name someone else already holds is
refused, not adopted — and removes it, with the objects codegen wrote
beside each binary, when the run ends on any path: all pass, a failure,
a test that does not compile. Nothing is written next to the sources.
`hale run`, `hale replay` and `hale bench` build the same way, into a
directory of their own. A binary that is to be kept is `hale build -o
<path>` (spec/projects.md). This replaces predictable names in the
shared temp directory (`hale_test_<pid>_<n>_<hash>`, `hale_run_<hash>`,
`hale_replay_<hash>`, `hale_bench_<hash>`); a tool that looked for one
of those paths while a test ran no longer finds it.

`hale test` compiles and runs its files **in parallel**: up to N at
once, N being `-j N` / `--jobs N` if given, else `HALE_TEST_JOBS`,
else the number of available cores; `-j 1` runs them one after
another. The job count changes the wall time and nothing else a
reader sees. The report is printed once every file is done, one
`ok` / `FAIL` line per file in sorted path order with each failure's
detail beneath its own line, then the summary; `--json` rows come in
the same order; the exit status is the same. A test's stdout and
stderr are captured with its own run, so one test's output never
lands under another's line. The runner changes no process-wide
state: every test binary starts in the cwd and with the environment
`hale test` was started with — plus `HALE_BIN`, the path of the
`hale` running the tests, when the caller did not set it, so a test
that builds a program of its own (a child it signals, a tool it
drives) builds it with the same toolchain (2026-09-24, GH #1039) —
and a vault of its own. Each test file runs with `HALE_VAULT_DIR`
set to a fresh directory, `<tmp>/hale-test-vaults-<uid>/<pid>-<n>`
(mode 700, under a root the runner refuses unless this user owns
it), removed when the file ends, and `HALE_VAULT_ADDR` unset. What
a test draws or reads through `std::secret` never reaches the
developer's vault, and no test reads a secret the developer holds
(2026-09-28; before it, a DNA fixture run by hand drew a throwaway
organization's entries into `~/.cache/hale/vault`). A test that
needs a second vault sets `HALE_VAULT_DIR` on a child it starts;
a child that is itself `hale test` gives each of its files one of
its own again. The file runs under a local habitat of its own as
well (GH #1653): `XDG_DATA_HOME` is the vault directory's `data`, and
`HALE_DNA_HABITAT` names the habitat under it outright (never the
caller's), so
an organism a DNA fixture births is a tenant of the file's habitat,
never of the developer's, and the compose projects run from under the
vault directory come down before it is removed (one that does not
keeps the directory for the next run's sweep). `HALE_TEST_KEEP_VAULT=1`
keeps every file's vault and habitat and prints where, to look at what
a test provisioned; a run killed before it removed its vaults has them
swept by the next, habitats with them, and a habitat whose vault was
removed before it came down is found by its compose working directory
and taken down too (`hale habitat sweep --test-vaults`). A working
directory is compared with the vault root as the filesystem resolves
both: compose records the physical path, so on macOS a vault under
`/var/folders/…` is recorded under `/private/var/folders/…`, and the
sweep, which compared the spellings, never matched one there. The sweep
waits at most 30 seconds on each docker call it makes: when docker does
not answer one (a daemon wedged on a project a killed run left), the
call is killed, the runner prints one warning naming the project it
was taking down (or the listing it was asking for), keeps what is left
for the next run's sweep and goes on to the tests; a test that needs
docker fails on its own (GH #2205; before it, every `hale test` on the
machine hung before its first test). A gone run's containers are removed
outright, `docker rm -f` by their project's exact label, before its
project comes down, and a test's habitat runs every service under
`restart: "on-failure:20"`, so a killed run's services neither come back
when docker restarts nor restart-loop until the sweep finds them
(spec/habitat.md, **Kept running**). A
test that shares a fixed resource
with another test — a port, a path, a record — is a test that races
under the default; a fixture takes its port and scratch directory
per run (2026-09-22, GH #1009; before it the files ran one after
another).

`check` and `verify` resolve the whole import graph, and a parse
failure **anywhere** in it — the target's own files, a library it
imports, a library that library imports — fails both, at the
offending file's own line and column, with the same exit status and
`--json` row any other error gets. That is the contract a gate rests
on: `check` never reports success on a tree `build` would refuse
(2026-09-19, GH #765; before it, an imported seed that failed to parse
left its declarations silently absent and both commands answered
clean). The `--json` half of that contract reached the target's OWN
files on the same day (GH #777): the parse path predated the JSON
reporting path and printed text to stderr, so a syntactic failure in
the seed being checked exited non-zero with an empty stream — a gate
saw a failure with nothing explaining it. Every parse diagnostic is
now a record like any other.

An input that could not be READ answers the same way. A target that
is not there, a `.hl` file of the seed that will not open, a file of
the import graph that will not open: each is one record,
`"kind":"io error"`, naming the path with the OS error as its
message and no position — `"line":0,"col":0`, because a file that
never opened has no text to be positioned in (2026-09-20, GH #806;
before it these printed a sentence on stderr and left `--json`
empty, so an environment failure and a crash were the same thing to
a gate). The text rendering is unchanged, and so is every command
without a machine-readable channel.

The ENTRY file of a build is in that set too. A `*_test.hl` that
will not open is a `hale test --json` row with `"status":"fail"`
whose `message` is the `could not read <path>: <os error>` sentence,
not an empty string (2026-09-20, GH #903; that one site still
printed at the failure and handed its caller nothing, so the row
reporting it carried no reason and the explanation went to stderr).

The **position** is not command-scoped. Every command that resolves
imports — `build`, `run`, `test`, `bench`, `replay`, as well as
`check` and `verify` — reports a diagnostic from an imported file as
`path:line:col: kind: message` with the offending source line and a
caret, at that file's OWN line and column. Each file of an import
graph is parsed at its own virtual base so the merged spans stay
globally unique; un-shifting by that base is part of reporting, not a
property of one command's reporting path (2026-09-20, GH #775; before
it, the commands with no `--json` channel rendered the bundle offset
against the file's own text, so the file name and the message were
right and the line and column were not).

Nor is the **path**. A diagnostic names its file by the file's
canonical path — absolute, symlinks resolved, with no `.` or `..`
component — in the text rendering, in a `note:` secondary location,
and in the `file` field of a `--json` record (the positionless
`io error` record above included), from every command, for the
target's own files and for every file reached through an `import`
alike. That is one string per file rather than
one per channel, which is what a consumer joining the two needs:
`check` used to print the canonical path an imported file was
recorded under while `build`, `run` and `test` printed it as the
resolver reached it (`/abs/app/../lib/second.hl`), and the target's
own files were named exactly as the command line spelled them, `..`
and all (2026-09-20, GH #822).

`hale test --json`'s rows follow the same rule for the same reason.
A row says which test RAN rather than where an error is, but a tool
joining those rows to `check --json` records on `file` needs one
string per file, and the row used to echo the command line — so
`hale test ../app/x_test.hl` and a `check` of the same seed named
that file differently (2026-09-20, GH #867). The human-readable
`ok <path>` / `FAIL <path>` lines keep the spelling the command
line used: they are read beside the command that produced them.

Nor is the **kind** of failure. A refusal raised by CODEGEN rather
than by the front end — a construct the checker accepts and the
backend does not support, a missing toolchain component the program
needs — is a located diagnostic like any other whenever it carries a
span: `path:line:col: codegen error: message`, with the offending
source line and a caret, from `build`, `run`, `test`, `bench` and
`replay` alike, byte for byte the same line from each. Every refusal
lowering hands a program carries a place (GH #1941): one raised with
none of its own is placed at the nearest enclosing site lowering was
crossing when it was raised — the innermost expression, else the
statement, else the locus member (a method, hook or handler), else
the declaration (a fn, a type, a locus) or `fn main` — so a refusal of a
`let`'s annotation, a signature or a locus's layout names a line as an
expression's always did (2026-11-14: `block used as expression has no
trailing expression` was a bare `codegen error:` line). One raised
inside a stdlib body is placed in the stdlib, whose spans are no
position in the program's files: it prints `codegen error: message (in
the standard library, <file>:<line>:<col>)`. The message says what is
wrong in the program's terms: a construct the compiler cannot lower yet
is introduced as `hale can't compile this yet: …` where it has no
location line to stand beside (the old `unsupported in codegen v0: …`
read as an internal stage's limit), a program error lowering finds
(`fn \`sign\` can reach the end of its body without returning a
value`) is the message alone, and a type is named as the checker names
it, never as the compiler's Rust representation (the `or raise` payload
mismatch printed `TypeRef("IoError")`). `refusals_are_located.rs`
(hale-codegen) holds every refusal of a fixture set of refused programs
to its line, and, beside the check/build agreement sweep in CI's
sanitizer job, every refusal any corpus program reaches to a place. A
codegen error with no span to point at (a toolchain component that is
missing, a link that fails) prints `codegen error: message` and nothing
else, from all of them. These commands have no
machine-readable channel, so this is a text contract only; `check`
never reaches codegen and is unaffected (2026-09-20, GH #848; before
it only `build` used the span, and the rest printed the error's Rust
debug form — `UnsupportedAt("…", Span { start: Pos(55), end:
Pos(60) })` — so `hale run` could refuse a program without naming a
line to open). `bench` names the bench file itself: it compiles the
file with the synthesized driver appended, read in place of the file,
with no temporary copy (2026-09-30, F.40 phase 2.2b; before it `bench`
compiled a copy it wrote beside the file and deleted, and re-labelled
the copy's positions).

Nor, finally, is the **rule set**. The checks that need the whole
program — the F.18 bare-callee rule and the bare-identifier and
bare-type-name rules that follow it (`spec/types.md` § *Calls to bare
names*) — are on for every command that HAS the whole program:
`check` and `verify` on a seed or a file, `build`, `run`, `test`,
`replay` and `bench`, which compile exactly what they bundle, and
`hale lsp`, which
loads the whole seed as `hale check <dir>` does, imports followed, and
typechecks it only once every member has read and parsed. A call to a name
nothing declares is therefore `path:line:col: type error: call to X:
no free fn, generic fn or fn-pointer binding with that name is in
scope` from all of them (2026-09-20, GH #911 B1 / #846; the callee
half was off on the build path, so the front end said that and the
backend answered `codegen error: unsupported in codegen v0: call to
X: …` — no file, no line, no caret, and a did-you-mean over
compiler-internal symbols. Two answers to one question, and the
useful one was the one the build did not give). `hale check <file>`
is given what `hale build <file>` is given — the file and its own
imports, no sibling — so it answers as the build does (2026-10-11;
it kept a permissive reading for a sibling's name until then, and
accepted the file its build refused).

Every command that compiles checks what it compiles the same way,
from one load: the seed and its imports, shaped by one sequence (the
`--env` constitutions, the desugars), with one set of form rows (each
`@form`'s `sync` discipline, sync inference's included), and checked with
the build's rules, and a check that reports an error is the command's
failure before anything is lowered (2026-09-30, F.40 phase 2.2b).
Before it each command had its own copy of that pipeline, and they
differed: `hale bench` typechecked nothing, so its only answers came
from codegen; `run <file>`, `test` and `replay` ran no sync inference
before their check; and `run <file>` bound no `--env`.

## `hale bench` — the Layer-3 runner

`hale bench [file | dir]` discovers `*_bench.hl` files (dir walk,
`vendor/` and dot-dirs skipped); every **zero-param free fn named
`bench_*`** is a benchmark. The runner appends a synthesized
driver `main` (a bench file must not define its own), checks and
compiles the result at the release profile with the same `hale.toml
[ffi]` pickup as build/test, and runs it; a check error is the
file's failure, and a warning is not printed. The driver self-calibrates Go-style:
batch sizes grow ×10 until one batch takes ≥100 ms, then the
final batch reports **ns/op** and **allocs/op**
(`std::diag::heap_alloc_count` deltas; shown as `-` in sanitizer
builds where the counting shim is absent). On macOS the shim is never
compiled, since it wraps the allocator through `-Wl,--wrap`, which
ld64 lacks, so allocs/op is never counted there and the report says
`allocs/op unavailable on macOS` in its place; `--json` gives
`allocs_per_op: null` (GH #2031). A `*_bench.hl` file is no member of
its directory's seed (spec/projects.md): a bench beside the code it
measures imports it with `import "." as app;`. `-run <substr>`
filters by bench name; `--json` emits one record per bench
(`file`/`name`/`iters`/`ns_per_op`/`allocs_per_op`) for CI.
Benchmarks may print their own output — non-report lines pass
through.

Still planned from the original design: stored baselines with
tolerance bands as a CI gate, and `-compare` external-language
equivalents. The `fn bench_*` magic-name convention (Go's
`Benchmark*` shape) is the resolved answer to the "grammar
extension or magic name?" question above — no grammar change.

## `hale doc` — the API-reference generator

Zero config. `hale doc [file | dir]` renders a seed's API
reference from `///` doc comments (the convention in
spec/tokens.md): every public top-level declaration — fns, loci
(with params, their documented methods and a main's `claims`), types,
topics, interfaces, consts, groups and constitutions (with their
claims, GH #2231) — with its signature and doc text. A claim is a
member written as it is in the source, its doc beside it, and a
group's signature is its declaration as written. Markdown to
stdout by default; `-o <path>` writes it; `--json` emits one
record per declaration (`file`/`kind`/`name`/`signature`/`doc`/
`members`) for tooling and agents. `__`-prefixed names and `main`
are internal and skipped; a file that doesn't parse is reported
and skipped with exit 1. Doc text is recovered positionally (the
lines directly above the declaration, stepping over decorator
lines). The parser attaches the same `///` comments to declarations
for the documents a surface generates (spec/tokens.md § Doc comments).

`hale doc --sigs [file | dir]` renders the same declarations as a
terse outline with no doc text: each one as written, comments
dropped and whitespace collapsed to one line, so defaults, `?`
fields, tags, decorators, `fallible(E)` and effects read as in the
source. A fn ends at its body's `{`; a locus keeps its head, its
`params` and `bus` blocks and its methods' heads, indented under it;
a constitution lists its claims by name and a group is its
declaration as written; `__`-prefixed names and
`main` are skipped as in the full reference. What the compiler
writes for a declaration is one `// generated:` line under it: an
enum's `E::name` / `E::parse` / `E::variants` / `E::index` (those
the enum pass writes for it, spec/types.md: none it would refuse, and
none whose word a variant of the enum takes), a `@form` locus's synthesized methods
(spec/forms.md), with what each answers (`T` the cell, `K` its key), and the `has_x` / `clear_x` flags of an `x?` field.
A method the cell cannot take is left out: `sort()` on a vec whose
cell has no ordering of its own (only `Int`, `Float` and `String`
do), `bump(key)` on a hashmap whose cell is more than its key and one
counter. The cell is resolved across the seed's files; one it cannot
resolve (a generic parameter, a type from outside the seed) keeps
the method with its condition beside it.
Each file opens with a `// <file>` line, by name. With `--json` it
is one record per line (`file`/`kind`/`name`/`signature`, and
`members` and `generated` when there are any). `--sigs --stdlib
[<query>]` does the same for the `std::` reference (a locus's params
as its first member; `effects` on each `--json` record).

`hale doc --stdlib` renders the `std::` surface instead: the
rename table supplies public paths, the bundled stdlib sources
supply decl shapes + `///` docs, a struct's documented fields among
them (mangled param types demangled; internal-typed params, fields and
methods hidden), the typecheck signature table supplies the
C-primitive-backed free fns that have no `.hl` decl, and the
compiler's table supplies the error types it declares. Every public
path has an entry or a page (below). The sources are all of them, the
ones appended only to a program that names them included: until
v0.53.0 those were left out, `std::http::Server` and the TLS options
with them.

It ends with the pages for what the language has built in and no
declaration states: `@form` and each form, `@repo`, `api::serve`, the
transports (`http::Rest`, `http::Rpc`, `mcp::Rpc`, `grpc::Rpc`,
`unix::Rpc`) and the hubs (`ws::Hub`, `udp::Hub`), under the heading
"built into the language" (`"kind": "builtin"` with `--json`). A page is
what it is written like, its rules in short and one whole program. The
name, its library path or a plain word finds it: `hale doc ws::Hub`,
`hale doc std::api::ws::Hub` and `hale doc Hub`, `hale doc @repo`,
`hale doc ring_buffer`. A word that names a page shows the page, then
only the entries named like the word. The pages are held to the
compiler by test: `hale verify` takes each program, a form's methods
are the ones `--sigs` writes and its program calls every one, and a
transport's fields are the ones its literal takes.

The spec/stdlib.md tables remain the canonical CONTRACT; the
generated reference is the browsable companion, and stdlib
declarations grow `///` docs namespace-by-namespace (metrics,
log, and BytesBuilder are done).

## `hale fmt` — the canonical formatter

Zero config, Go-style: there are no options that change the output.
`hale fmt [paths]` formats `.hl` files in place (no path = the
current directory tree; `vendor/`, dot-directories and any directory that
holds a `.hale-fmt-frozen` file are skipped, whether walked into or named —
the marker freezes a recorded fixture whose tape is keyed on its bytes; a
file named on the command line is still formatted, and tools that format
on their own (graft) honour the marker too);
`--check` lists files that would change and exits 1 (the CI gate);
`--diff` previews without writing; `--stdin` filters stdin→stdout
for editor integration.

What canonical form means (a token-stream formatter — the author's
line breaks are PRESERVED, gofmt-style, wherever a line fits, but for
a seam's, which the shape rule below sets; a line wider than 100
columns is broken by the width rule below):

- **Indentation** — 4 spaces per bracket depth. A closing bracket
  returns to its opener's line indent; brackets opened together on
  one line indent their contents once. Bracket-less continuation
  lines (a leading `&&`/`.`, a trailing binary operator on the
  previous line) get one extra level.
- **Spacing** — canonical pair rules: binary operators spaced,
  unary `-`/`!` tight to their operand (a `-`/`+` is unary where
  no operand ends before it; a reserved word right after `.` is a
  field name and ends one, so `err.closure + " "` stays binary —
  GH #1064), `.`/`::`/`..` tight,
  nothing inside `(` `)` `[` `]`, literal braces spaced
  (`Rec { key: 1 }`, `{ }`), `:` tight-left, generic angles tight (`Holder<Int>`), lifecycle
  parens tight (`run()`).
- **Blank lines** — collapsed to at most one; none at file start;
  exactly one trailing newline. Intra-line alignment padding
  (`let x   = 1;`) collapses to single spaces.
- **Comments** — preserved verbatim in position: own-line comments
  indent with the code, trailing comments sit one space after it.
- **Block strings** (spec/tokens.md § Block strings) — the closing
  fence stands one level deeper than the line the literal opens on,
  and every line of the text keeps its distance from it; lines of
  whitespace alone are emptied. The value never moves.

**Width.** A line wider than 100 columns is broken, and
a line that fits is left as written: the width rule never joins lines. The width
counts the code: a trailing `//` comment does not count, nor do the
lines of a block string's text. A line is broken canonically for its
shape, the outermost shape first, then each resulting line that
still does not fit, the same way:

1. statements written on one line: one statement per line;
2. a block written on one line (`{ a; b; }`, a `match`'s arms, a
   type's fields): one statement, arm or field per line, and what
   follows its `}` on the line (but `else`) on a line of its own;
3. a list the author already broke (a line of `a, b, c,`): one
   element per line;
4. an `||` chain, else an `&&` chain: one term per line, the operator
   leading, one level in (`||` binds loosest, so its terms are the
   chain's and an `&&` inside a term stays on the term's line while
   it fits); else a `+`/`-` chain: broken before the operator, as many
   terms to a line as fit. A block's `{` after a broken chain goes on
   a line of its own at the statement's indent, so the body sits
   under the `if` and not under the chain;
5. the widest call, record literal, array or parenthesis: one
   argument or field per line, the closer back at the opener's indent,
   and for a call or a record literal a trailing comma (a
   declaration's parameters, a pattern and the forms inside `claims`,
   `bus`, `bindings`, `enum`, a `closure` and an annotation get none:
   the grammar takes none there);
6. a bracket left open at the end of the line: one element per line
   after it.

A line with none of these (a long string literal) stays as it is.
Wrapping is idempotent because a wrapped line fits: fmt of fmt output
is a no-op.

**Shape.** One rule holds whatever the width, and it is the one place
fmt moves the author's line breaks rather than only adding them: a seam
(spec/semantics.md § Seams) is always multi-line, one hop per line,
however few hops it has and however short they are. The chain's head
(the callable form's parameter, the closed form's source) opens the
body's first line; every pipeline `->` (one at the body's own level,
followed by its `self` hop) opens a line of its own, one level deeper
than the head, with the hop's path and the chain's `;` on it; an `or
end;` or `or violate NAME;` clause and the body's closing `}` stand on
lines of their own. A line break written inside a hop, or after an
arrow, goes, and so does a blank line among the hops. The signature's
return arrow, a `->` inside the head's brackets, and every `->` outside
a seam are not hops and are left alone. Comments keep their place: one
trailing a hop stays on its line, and one on a line of its own among the
hops indents with them.

```hale,fragment
seam answer(frame: String) -> String {
    frame
        -> self.wire.decode
        -> self.desk
        -> self.wire.encode;
}
```

Safety: the formatter re-lexes its own output and refuses to write
unless the semantic token stream is byte-identical to the input's
(a block string, re-indented, is held to its value instead, and the
trailing commas the width rule adds are the one new token, each at the
offset the formatter recorded) — a formatter bug can mangle
whitespace, never what the compiler sees. A trailing comma goes only
where the grammar takes one; should one land where the output no
longer parses, fmt wraps the file again without them. Files that don't lex are reported and left untouched.
Formatting is idempotent; the corpus test
(`hale-syntax/tests/fmt_corpus.rs`) holds every fixture example and
stdlib source to both properties, and every `.hl` file in the
repository and every program embedded in a Rust test to them at 100
columns and at 40.

## Test assertion library

Provided by `std::test`. Not a separate testing framework; the
language's stdlib includes test primitives.

### v0.1 (sealed m87, m88)

Three primitives, all written purely in Hale:

```hale
fn main() {
    std::test::assert(2 + 2 == 4, "trivial arithmetic");
    std::test::assert_eq_int(answer(), 42, "answer");
    std::test::assert_eq_str(greet("world"), "hello, world", "greeting");
}
```

The test-runner contract is exit-code based:

- **Pass** = exit 0 with **no stdout**. A test program that
  runs to completion silently has passed. Stderr is not inspected:
  a test may write progress or diagnostics with `eprintln` and
  still pass.
- **Fail** = non-zero exit code with `ASSERTION FAILED: <msg>`
  (and, for `assert_eq_*`, `expected: X / actual: Y`) on
  stdout. The first failure short-circuits.

A `.hl` test program is just an ordinary Hale binary.

#### What runs after a failed assertion (GH #717)

A failing assertion prints its diagnostic, **records** the failure
and returns. It does not terminate the process from inside the
assertion. What happens next is fixed:

1. **Nothing else in the test body runs.** Control leaves `fn main`
   at the failing assertion's call site. Every later
   `std::test::assert*` is also a no-op against the recorded
   failure, so there is never a second `ASSERTION FAILED` line and
   never a second diagnostic.
2. **`fn main`'s ordinary teardown runs**, exactly as it does on a
   normal return: cooperative-pool workers are joined, the bus
   queue is drained, and every locus `let`-bound in `main` before
   the failing assertion dissolves — reverse declaration order,
   child cascade, `dissolve()` bodies and all (`spec/memory.md`
   § Lifetime rules, § Drain cascade). A locus born *after* the
   failing assertion never existed and is skipped.
3. **The process then exits non-zero** (code 1), so the exit-code
   contract above is unchanged.

**Outside `main`'s own frame** (2026-10-12) — inside a free `fn`, a
locus method, a `run()`, a bus handler, an `on_failure` body — a
failed assertion tears the tree down the same way, from where it
failed:

1. **Nothing after it runs** on the main thread: the frames under it
   are never resumed.
2. **What `main`'s teardown would reach is torn down**: the drain is
   raised (every `run()` that watches `self.draining` ends, a wait in
   progress returns early); the head of `main`'s test-failure exit
   runs (the ingress quiesce, the wait-abort, the pool join, the
   reader stop); the pinned threads a frame holds are joined; then
   every locus a body on the main thread holds — its `let`-bound and
   frame-kept loci, the main locus and its fields' cascade, a
   statement literal whose `run()` was under way — is drained and
   dissolved, innermost first, `dissolve()` bodies and all.
3. **The process exits 1.**

The main thread keeps a registry of those instances for this: each is
registered once it is built and removed where its own teardown
begins, with its declaration's teardown, the deferred entry's spine.
The compiler emits the registry's upkeep only in a program that has an
assertion outside `main`'s frame. An assertion that fails on another
thread — a pinned locus's, a pool's worker — raises the drain and asks
`main` to tear down at its next park point (a sleep slice, a `yield`,
a drain, or the back-edge of a loop the drain ends, before anything
after the loop runs): the body that failed runs on to its end (its later
assertions are no-ops), so the joins complete; and if `main` reaches
an exit first, the exit code is still 1. Teardown of what another
thread's own frames hold is that thread's lifecycle's, which the
drain ends.

It is still **not** exception unwinding: a failed assertion is not a
value, not catchable, and runs no code of the frames it leaves but
their loci's teardown. A test that must release something — a
subprocess it spawned, scratch state it created, a socket, a lock
file — releases it in the `dissolve()` of a locus the test owns, in
`main` or below it. That is the supported cleanup route, and it
cleans only what the test owns. There is no runner-owned cleanup
hook, and none is needed.

**Process kill is a separate case.** `SIGKILL` (and a hard crash)
cannot be intercepted by anything: no `dissolve()` runs, no atexit
handler runs, and a child or scratch directory the program owned
outlives it. That is a property of the platform, not of the
assertion path — a test whose resources must survive a `kill -9`
of the runner needs an external reaper (a process group, a cgroup,
a supervising harness), and Hale does not provide one. A failed
assertion and a `return` from `main` run the dissolve cascade; a
runtime panic runs atexit-registered cleanup but not the cascade;
`SIGKILL` runs nothing at all.

### The compiler's own Hale-language suite

`tests/hale/` holds `*_test.hl` programs that test the language in
the language, run by `hale test` and wired into the workspace suite
(`crates/hale-cli/tests/hale_native_suite.rs`). Run them directly
with `hale test tests/hale`.

A behaviour test belongs there rather than in a Rust integration
test when it is "run a program, check what it computed". Two things
change in the move:

- **The expectation stops being transcribed.** The Rust form
  compiles a program that *prints*, then substring-matches the
  output from another language. The Hale form asserts next to the
  code — no second copy to drift. It is also stricter:
  `assert_eq_int(n, 42)` rejects what `stdout.contains("a=42")`
  accepts, because the latter also passes on `a=421`.
- **The program gets typechecked.** The harness build the Rust
  codegen tests call (`build_source` in `crates/hale-codegen/tests/support/build.rs`)
  loads and lowers but never gates lowering on the checker, so those
  programs are compiled and executed without ever being checked.

What stays in Rust is anything asserting on *compiler output* rather
than program behaviour: diagnostics, IR shape, leak counts,
observation records.

### What landed vs what's still aspirational

| Surface | Status |
|---|---|
| `std::test::assert(cond, msg)` | sealed m87 |
| `std::test::assert_eq_int(actual, expected, msg)` | sealed m87 |
| `std::test::assert_eq_str(actual, expected, msg)` | sealed m87 |
| `std::test::assert_near(actual, expected, tolerance, msg)` | shipped 2026-10-12 (Float within a tolerance) |
| `assert_neq` / `assert_neq_int` / `assert_neq_str` | not shipped |
| `assert_rejects(...)` (compile-time errors) | not shipped — needs compiler-level surface |
| `assert_closure(name, tolerance)` | not shipped — needs closure-test introspection |
| `mock_locus<T>(...)` | not shipped |
| `bench_iter(n, f)` | not shipped |
| `hale test` CLI runner | shipped — discovery→compile→run→report driver over `*_test.hl` (`-run`, `-j`, `--json`), files in parallel |

## Determinism

**Single-pool execution is deterministic.** A program whose loci
all run on the main cooperative scheduler — no `placement`
pinning, no additional pools — produces the same publishes and
the same deliveries in the same order on every run, given the
same inputs. This is a guarantee, not an observation: one pool
is one consumer thread by construction (`spec/runtime.md`
§ Scheduler — the same invariant dispatch devirtualization rests
on), handlers run to completion, and the main-thread bus queue
drains FIFO, so there is no scheduling freedom for an order to
vary within.

"Given the same inputs" is load-bearing: time, entropy,
environment, FFI returns, and socket reads are inputs, and a
program that consumes them may compute differently even though
its scheduling cannot reorder. Whether a body reaches those
inputs is a compile-time question — `@deterministic`
(`spec/verification.md` § Effect assertions) asserts it, and
`frontier::infer_effects` answers it without any annotation.

Pinned: `crates/hale-codegen/tests/replay_determinism.rs`
compares the complete ordered `BUS_PUBLISH`/`BUS_DELIVER` record
sequence of a multi-locus cascade across repeated runs. A
divergence there is a runtime bug, never a flaky test.

Multi-pool programs get no ordering guarantee across pools
today: each pool's single consumer thread has a well-defined
per-consumer delivery order, but the interleaving between pools
is OS scheduling. Recording that per-consumer order (and
replaying it) is the record/replay track — GH #296.

## Property-based testing

Reserved as a future extension. The language's strong
type-and-discipline surface makes property-based testing
particularly natural — you can declare properties that should
hold for all inputs and let the runner generate counter-examples.
Not in the v0.1 stdlib.

## Continuous integration

The toolchain emits machine-readable output:

- `hale test --json` produces JSON test results (per-test pass/fail,
  per-test timing, error messages).
- `hale bench --json` produces JSON benchmark output (per-bench
  time, allocations, comparative table if `-compare` given).
- `hale check --json` produces JSON diagnostics.

CI consumes the JSON; standard reporters (JUnit XML, GitHub
Actions annotations, etc.) are downstream conversions.

## What writing this surfaces (for resolution)

1. **`bench` annotation: keyword, attribute, or naming convention?**
   Go uses `BenchmarkName`. Rust uses `#[bench]`. Hale has
   neither attributes nor magic-name conventions yet. Decision
   pending; probably an attribute (`@bench fn ...`) added to
   the grammar in v0.2.
2. **Determinism.** ~~Does the runtime need deterministic
   scheduling for benchmark consistency?~~ Resolved for the
   single-pool case: it already has it, by construction — see
   § Determinism above. Deterministic *re-execution* of
   multi-pool programs is the record/replay track (GH #296);
   forcing deterministic scheduling in production is an explicit
   non-goal there.
3. **External-language toolchain access.** `hale bench
   -compare` needs `go`, `rustc`, `erlc`, etc. on PATH.
   Documenting this clearly is dev-experience work.
