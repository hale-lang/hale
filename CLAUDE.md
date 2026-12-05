# Claude Code entry point

The canonical agent prompt for this repo is [`AGENTS.md`](./AGENTS.md).
Read it first.

`AGENTS.md` targets agents writing `.hl` programs. If you're
working on the language itself (compiler / runtime / spec), the
older role-organized briefs under [`agents/`](./agents/) still
apply:

- [`agents/library-dev.md`](./agents/library-dev.md) — adding to
  the stdlib or writing an Hale library.
- [`agents/compiler-dev.md`](./agents/compiler-dev.md) — working
  on the compiler / runtime / spec.

## Build + test (compiler work only)

```sh
cargo build --release
cargo nextest run --release --workspace
```

**Run the suite in parallel.** It used to require
`--test-threads=1` because ~131 test files wrote their compiled
binary to a temp path with no uniquifier (mostly
`temp_dir()/lotus_test_{name}`), so two tests could race on one
path — "text file busy", or worse, a test silently executing
another test's binary.

That is fixed structurally: every test builds through
`harness::unique_bin` (pid + process-local counter), and
`harness_paths_are_unique.rs` fails the build if a new test
rolls its own. No test hands a child a port it drew (bind `:0`,
read the number, close — free, not reserved: another test can bind it
before the child does). A program that serves binds port 0 and the
test reads the port back from `/proc` (`support/child.rs`:
`tcp_port`, `udp_port`, or the program asks
`std::io::tcp::__local_port`); one that must know its address before
it binds takes a `child::Reserved` one, which the test holds on
`127.0.0.1` while handing out `127.0.0.100:<port>`. The same guard
file refuses a new draw. No test mutates
the process environment either — a build knob travels on
`hale_codegen::BuildOptions` (every build knob is a field; codegen
reads no environment variable, and `hale-cli`'s `build_env.rs` is the
one function that turns the environment into those fields) or, for a
child, on `Command::env`, and the same guard file refuses a new
`set_var` anywhere (GH #843). A test builds with `build_opts::options()`
(`support/build.rs`): `BuildOptions` has no `Default`, because the
runtime-object cache is the caller's to choose, and a test's is its
checkout's `CARGO_TARGET_TMPDIR` — content-addressed, so the run's
processes share it safely and it stays warm from run to run (a directory
per test would recompile the runtime's C, about 3 s, in every test
process). Serial runs still
work, they are just slower and no longer buy anything:

```sh
# one integration test file in hale-codegen: its area binary, then the file's module
cargo test --release -p hale-codegen --test bus_topics topic_phase2::
```

**Test files are built as area binaries.** `hale-codegen` and
`hale-cli` list their test targets in `Cargo.toml` (`autotests =
false`) instead of letting cargo find one binary per file: each
`tests/<area>.rs` is a binary whose `#[path = "<file>.rs"] mod
<file>;` lines pull the area's files in as modules, so the crate links
once per area, not once per file (352 links became 39 for codegen).
Files keep their paths and names; a test is `<file>::<fn>`. A new
`tests/foo.rs` joins an area with one line in its root, or is its own
`[[test]]` when it needs a process to itself (it mutates the
environment, is a guard, or CI names it); `every_test_file_is_built`
fails if a file is in neither, since an unlisted file would silently
never run. Each file still includes `support/harness.rs` for itself,
so `unique_bin` names carry the file's name inside an area binary.

**`cargo test` has to agree with nextest.** CI runs the suite
only through nextest, which gives every test its own process —
so two shapes are invisible to it and land on whoever types
`cargo test` instead:

- libtest runs a binary's tests as **threads of one process**,
  so anything process-wide that two tests in the same file
  touch — the environment, the cwd, a fixed temp path — races.
  Fix that at its cause: a per-test path from
  `harness::unique_bin`, a knob on `BuildOptions` or on a
  child's `Command::env`, or delete the shared thing. Never
  `--test-threads=1`, and never a serializing attribute.
- `cargo test --doc` compiles the code blocks in `///` and
  `//!` comments as Rust — **including indented ones**, which
  need no fence to become a doctest — and nextest does not run
  doctests at all. A block that is not Rust (an ABI sketch, a
  diagram, an `.hl` snippet) must be fenced and tagged `text`;
  `ignore` only for real Rust that cannot stand alone, with the
  reason beside it.

**A pull request runs the compiler suites; the merge queue runs
everything.** `scripts/ci-scope.sh <base> <head>` prints `prose=`,
`dna=`, `cli=`, `assets=` and `face=`. `dna` is true for a change under `dna/`
(but the face's browser parts, below) or `iris/`,
the host code that runs them (`hale-dna`, `hale-iris`, hale-cli's dna,
iris, fleet and mcp verbs, the generated API clients and its `dna_*`
tests), the DNA suite and its
support code, the workflows, `.config`, `scripts/` or the API contract
programs. `cli` is true when `dna` is, or for a change to hale-cli and
the crates only it builds, `tests/hale` or the workspace manifests. `face` is true
when `dna` is, or for a change only to the face's browser app, browser
tests, notes or npm manifests (`dna/face/web`, `dna/face/tests`,
`dna/face/*.md`, `dna/face/package*.json`); the face's head code
(`dna/face/service`, `standard`, `examples`, `start.sh`) stays a DNA
path. All three are true when the base is unknown or the diff empty. A
PR runs the `dna` job only when `dna` is true, the `face` jobs only when
`face` is, the `cli` jobs only when `cli` is, and never `parity` or `cross`: a compiler PR's checks are
`quick`, `codegen`, the sanitizers and the `hale fmt --check` gate in
the codegen build. The merge queue runs the full suite on the merge
group before anything reaches `main`, and `main`'s own push run is the
full suite as well, so a DNA or cli failure a compiler change causes
stops it in the queue. `scripts/ci-scope-test.sh` pins the scope on
synthetic diffs.

**Releases are milestones; nightlies run daily** (`nightly.yml`, through the `build-binaries.yml`/`build-image.yml` a `v*` tag uses, publishing a `nightly-YYYY-MM-DD` pre-release and `:nightly`).

**CI tests from archives, built once.** `quick-build`, `build-cli` and
`build-codegen` each compile a family's test binaries and hand them on
as a `cargo nextest archive`; the `quick`, `cli`, `dna` and `codegen`
jobs extract it in place and run a partition of it without compiling.
A test that reads something under `target/` by path at run time (not a
binary a test runs through `CARGO_BIN_EXE_*`, which the archive
carries) needs it named in the `archive` profile of
`.config/nextest.toml`, or it is missing on CI only. The DNA suite's
job count and `HEAVY` in `dna_native_suite.rs` move together.

The `parity` job in `.github/workflows/tests.yml` gates both:
the workspace doctests, plus the test binaries that share
process-wide state, run under libtest's threads.

```sh
cargo test --release --doc --workspace
```

The DNA domain proof runs the same way, and its **slices may run
in parallel** — each slice's leftover-process guard blames only
the processes its own fixtures started, so a neighbouring slice,
or another checkout's DNA run on the same box, cannot fail it
(GH #872):

```sh
cargo test -p hale-cli --test dna_native_suite
```

A DNA fixture never invents a port. `dna::free_port(index)` (in
`dna/core/workspace.hl`, beside `run_tool` and `wait_scale`) binds
a candidate on the loopback before handing it back, so a port
another listener holds is stepped past instead of reaching the
fixture as "the service never came up" (GH #873). Give each
service of one fixture its own `index` — closing the probe frees
the port again, so the same index answers the same port twice.

A fixture's scratch root comes from `dna::scratch_root("<what>")`
and goes at the end through `dna::scratch_done(root)` (GH #909).
`scratch_root` makes `/tmp/dna-<what>-<pid>` and records it with
the slice that started the fixture, so a fixture killed before its
end still has its root collected — the suite sweeps the roots
carrying its own `HALE_DNA_SUITE_TAG` when the slice ends, however
it ends, and never a root it did not stamp. To look at what a
fixture built, run it under `HALE_DNA_KEEP_SCRATCH=1`: both the
fixture and the sweep leave everything where it is, and the
fixture says where. The fixture's vault is `hale test`'s, one per
file; add `HALE_TEST_KEEP_VAULT=1` to keep that too.

```sh
HALE_DNA_KEEP_SCRATCH=1 HALE_TEST_KEEP_VAULT=1 hale test dna/tests/<name>_test.hl
```

A fixture's body never runs a repository's compose services. A
repository body (`dna dev`/`dna run` on a root with no Hale source)
brings up the compose file at its root (ruling 11), which would pull
and build real images and bind their fixed ports, so the DNA suite
starts every fixture under `HALE_DNA_COMPOSE=off`, and a fixture that
starts a repository body says `HALE_DNA_COMPOSE=off` on it as well, so
a run by hand is as safe. Only a fixture about compose opts in, with
`HALE_DNA_COMPOSE=on` on its own body (`repository_sense_test`), a
compose project of the organism's own, and its containers taken down
however the fixture ends.

The process harness's acceptance is a from-scratch cycle on canned
models (`scripts/dna-cycle/`): an organization opened around the todo
repository, a position opened and filled, one ask delivered by the
editor, one by a leg's tool loop through a canned OpenAI-compatible
gateway, one by a scripted person session over `hale mcp`, an
Assessment, a re-ingest, and a teardown that leaves nothing. It needs
docker compose, systemd --user and python3 with `yaml`, spends nothing,
and takes about eleven minutes a cycle:

```sh
cargo build --release && scripts/dna-cycle/cycles.sh 3
```

The repo also tests the language *in* the language:

```sh
hale test tests/hale        # or: cargo test -p hale-cli --test hale_native_suite
```

Prefer a `*_test.hl` there for "run a program, check what it
computed" — the assertion sits next to the code instead of being
transcribed into a Rust substring match, and it gets typechecked
(`build_opts::build_source`, the codegen tests' harness build in
`support/build.rs`, loads the program as a seed but does not gate
lowering on the check). Keep assertions about *compiler output* — diagnostics,
IR shape, leak counts — in Rust.

Memory bugs have their own gate. The compiled-corpus oracle
(`crates/hale-codegen/tests/corpus_oracle.rs`) runs every example
fixture under exit, deadline and AddressSanitizer oracles:

```sh
LOTUS_ASAN=1 cargo test --release -p hale-codegen \
    --test corpus_oracle -- --ignored --test-threads=1
```

The ASan oracles run on a Mac too, with the Command Line Tools'
`clang`. Apple ships no LeakSanitizer for arm64 macOS, so there they
run under `harness::ASAN_LEAKS` = `detect_leaks=0` and catch
use-after-frees and overflows; leaks are Linux's (CI). A cached
sanitizer runtime object is keyed by the host `clang`'s release, so a
developer-tools update recompiles it instead of failing the link on
`___asan_version_mismatch_check_apple_clang_<N>` (GH #1952).

Locus ownership has a generated matrix rather than hand-written
cases: `crates/hale-codegen/tests/ownership_matrix.rs` builds every
position × type × context (1519 cells) and runs four oracles on each
— `dissolve()` tag counts, `LOTUS_ARENA_RESIDENCY=1`, an ASan run,
and the inline-vs-`let` differential. The default is a ~90-cell
sample (~16 s); `HALE_MATRIX=full` runs all 1519 (~160 s) and belongs
in a nightly job:

```sh
cargo test --release -p hale-codegen --test ownership_matrix
HALE_MATRIX=full cargo test --release -p hale-codegen --test ownership_matrix
```

The lifecycle has one too: `crates/hale-codegen/tests/lifecycle_matrix.rs`
generates a program per failure phase × tree position × domain (168
cells, 109 of them programs; the rest are named as unwritable under
the rule that refuses them, or as having no path) and holds each to
its outcome word, the lifecycle trace against its plan, ASan on the
sample and the `let`-bound differential. The default is a 52-program
sample (~10 s); `HALE_MATRIX=full` runs all 109 (~12 s), and
`HALE_MATRIX_ASAN=full` puts ASan on every cell it runs, not only the
sample's:

```sh
cargo test --release -p hale-codegen --test lifecycle_matrix
HALE_MATRIX=full cargo test --release -p hale-codegen --test lifecycle_matrix
```

The cells that fail today are named in each matrix's `KNOWN_OPEN` table and
are asserted to FAIL, so the matrix is green on `main`; when a fix
closes one, the cell goes green and the table entry has to go.

An ASan build turns the arena's chunk recycling OFF
(`LOTUS_NO_CHUNK_POOL`, defaulted on by the sanitizer cflags —
GH #816). Without that, `lotus_arena_destroy` hands a dying
arena's chunks back out with their bytes intact, so a
use-after-free reads memory the process still owns and the
sanitizer says nothing — which is how four of them shipped. Set
`LOTUS_NO_CHUNK_POOL=1` on an ordinary build to chase a suspected
one without a sanitizer rebuild.

Codegen requires **LLVM 18** dev libs with `llvm-config-18` on
PATH (or `LLVM_SYS_180_PREFIX` set); `inkwell` is pinned to
`llvm18-0`. LLVM 17 / 19 / 20 will not link.

To spot-check a compiler change against a real `.hl` program
without installing:

```sh
cargo build --release          # the WHOLE workspace
./target/release/hale run path/to/prog.hl
./target/release/hale build path/to/prog.hl
```

**Build the workspace, not `-p hale-cli`.** `std::ts` links against
`libhale_ts_shim.a`, produced by the `hale-ts-shim` crate — and
`crate-type = ["staticlib"]` means no crate can declare a Cargo
dependency on it, so `cargo build -p hale-cli` never builds it and
the resulting `hale` refuses every `std::ts` program (GH #808).

The in-tree `.hl` corpus lives at
`crates/hale-codegen/tests/fixtures/examples/` (the broadest
acceptance surface — `crates/hale-syntax/tests/examples.rs`
parses all of them).

**The allocation-summary pins key a site by its fn, not its bytes.**
The `alloc_summary_*` tests in `hale-types` pin, per target (the
corpus, `tests/hale`, the DNA seeds), the leak sites and dump lines a
correction moves. A leak site is written `<fn> <Kind> #<n> <Reason>`
(`Provider::submit CollectionInsert("vec") #1 InvokedUnboundedly`),
`n` counting the fn's sites of that kind in the fn's order, and a dump
line carries `#<n>` where the summary prints `@<start>..<end>`
(`crates/hale-types/tests/support/site_keys.rs`). A span is a byte
range into the merged seed, so an edit anywhere earlier in the seed
used to move every later pin; the ordinal moves only when the fn
itself gains, loses or reorders a site of that kind. A pin that fails
is a real change to a verdict, a count or which sites exist: classify
it, then take the new value from the assertion's `left:` side. A new
`tests/hale` program is a new target of three of these tests (the
run-to-exit count, `CALL_LINES_ONLY`, `per_target_moves`), so run them
together:

```sh
cargo nextest run --release -p hale-types --test alloc_summary_correction \
    --test alloc_summary_construction_correction --test alloc_summary_reclaim_boundary
```

## CHANGELOG entries are fragments

A user-visible change gets a CHANGELOG entry, but not in
`CHANGELOG.md`: it goes in `unreleased/<pr-number>.md`, one file
per PR, worded exactly as the bullet would read under
`## Unreleased` (a `### heading` line and its bullets, or bullets
alone). Open the PR, then add the file under its number in a
second push. Two PRs that land the same day then touch two files
instead of one hunk, so neither rebases over the other's entry.

**Every fragment declares its breaking changes** (STABILITY.md):
either a line reading exactly `Breaking: none`, or a `### Breaking`
heading with one bullet per break, each naming what stops building
or behaves differently and how to migrate. Never both, never
neither. A break is anything that can make a program that built
under the previous release stop building or behave differently, a
newly refused form included, even one that never did anything useful.
In the stable tier (`spec/stability.toml`) a removal warns with a
`deprecated:` warning for a minor release before it is refused, and
a patch release carries no semantic change at all. The `changelog
fragments` CI job runs `scripts/changelog-check.sh`, and the fold
refuses a fragment that declares neither.

At release, `scripts/changelog-fold.sh vX.Y.Z "headline"` folds
the fragments in PR order under the next version's heading and
`git rm`s them, gathering every fragment's Breaking bullets under
one `### Breaking` heading at the top of the version (`None.` when
there are none); the release page is written above that
item-level list by hand. `hale fmt` walks only `.hl` files and the
CI `scope` job classifies the directory as prose, so a fragment
alone is a docs-only diff.

## Downstream projects are never named

`hale` is public. Downstream users' project names, app names, venue
or counterparty names, and internal architecture are **not**.

Attribute findings as **"downstream handoff"** (the established
convention) in CHANGELOG entries, commit messages, code comments,
test doc-comments, PR titles and PR bodies. Keep everything
technical — the measurements, the shapes, the reproducers, the
reasoning. Only the identity goes.

This matters most exactly when a friction report is good: a detailed
one carries the reporter's architecture, and a verbatim quote leaks
it. Rename domain-specific identifiers too (a topic named after a
real message type becomes `SharedTopic`).

## Repo conventions

- **Hale** is the language. **lotus** is the runtime substrate.
  C-runtime symbols stay `lotus_*` by design.
- The spec under `spec/` is the canonical contract. It describes
  shipped behavior, not aspirations. If the impl changes
  user-visible behavior, the spec changes in the same commit.
- The `docs/` mdBook is the pedagogical companion to `spec/`. When
  a spec change alters user-facing surface or behavior (a new
  keyword, lifecycle method, sugar, diagnostic, or semantic
  rule), update the relevant `docs/src/` chapter in the same
  change — the book is easy to forget and drifts silently.
- The user owns commit cadence — never commit without an
  explicit ask.
- Don't generate planning / status / progress markdown files in
  the repo.
