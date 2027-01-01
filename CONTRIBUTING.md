# Contributing to Hale

Hale is early and moving fast, but contributions are very welcome —
especially a second set of hands on the compiler, the standard library,
and the docs.

## Two kinds of work

- **Writing Hale programs / libraries.** Start with
  [`AGENTS.md`](./AGENTS.md) — the canonical guide for `.hl` authorship
  (a tight read for humans, too) — and
  [`agents/library-dev.md`](./agents/library-dev.md) for stdlib and
  library work.
- **Working on the language itself** (compiler / runtime / spec). See
  [`agents/compiler-dev.md`](./agents/compiler-dev.md), plus the build
  notes below.

## Build & test

Codegen needs **LLVM 18** dev libraries with `llvm-config-18` on `PATH`
(or `LLVM_SYS_180_PREFIX` set); `inkwell` is pinned to `llvm18-0` —
LLVM 17 / 19 / 20 will not link.

```sh
cargo build --release
cargo nextest run --release --workspace
```

Run it in parallel — `harness::unique_bin` gives every compiled
test binary a collision-proof path, so the `--test-threads=1`
this used to need is no longer necessary. To spot-check a change against a
real program without installing:

```sh
./target/release/hale run   path/to/prog.hl
./target/release/hale build path/to/prog.hl
```

Use a whole-workspace `cargo build --release` for that binary, not
`cargo build -p hale-cli`: `std::ts` links `libhale_ts_shim.a`, and
because `hale-ts-shim` is `crate-type = ["staticlib"]` nothing can
declare a Cargo dependency on it, so `-p hale-cli` leaves it unbuilt
and the resulting `hale` refuses every `std::ts` program (GH #808).

The in-tree `.hl` corpus lives at
`crates/hale-codegen/tests/fixtures/examples/` — the broadest
acceptance surface.

## Which checks run?

For a PR into `main`, run `bash scripts/ci-scope.sh origin/main HEAD` to
preview the Linux jobs. The queue checks the combined change, including
earlier pending PRs. The push checks the actual change to `main`.
Every plan checks the scope tests and changelog fragments. All except
README/art-only changes run the six quick partitions (parser, types,
model, graph, stdlib and corpus).

| Diff | Additional Linux PR checks |
|---|---|
| README and assets alone | None |
| Prose | Embedded spec |
| Browser app alone | Embedded spec, Face API and browser |
| DNA or Iris app | Formatting, CLI, DNA, Face API and browser |
| Verification alone | Formatting, CLI, Lean replay and full Lean corpus |
| Shared compiler | Verification checks, codegen, DNA, Face, ASan/UBSan and TSan |
| Runtime, codegen, build infrastructure, unknown paths or unusable diff | Full suite |

`scripts/ci-scope.sh` also prints `lean_shadow=run|skip|n/a`: what a
registry-driven Lean selector would decide, from `scripts/lean-reads.txt`
(generated from the graph registry: every path whose change reaches the
Lean emitter through a family it reads, and each listed module file's
directory). A verification-classified path in a mixed diff is `run`
before the list is consulted. It is shadow only: the `scope`
job echoes it to its summary and nothing reads it. Compare it with the
`lean` job's outcome over a stretch of PRs before letting it narrow a plan.

The full Lean corpus gates verification and compiler PRs. Scoped merge
groups and main pushes keep Lean replay and the differential sample
without repeating that full corpus. Full plans always include it.

The verification plan covers Lean, the CLI proof emitter and importer,
their fixtures and the scripts listed in [the classifier](scripts/ci-scope.sh).
Shared type checking, application model and CLI options take the compiler
plan. Mixed changes keep the broader plan or run in full. The full Linux
suite adds cross-target execution, parity, doctests and GenMC, and runs
every job above. The separate docs and site workflows keep their own
triggers. Stacked PRs targeting feature branches keep the path-triggered
Lean corpus check until retargeted.

On `main` development PRs and queue entries the macOS gate only checks
scope. Main pushes run ARM64 proof replay for verification, the macOS
matrix for DNA, and both for compiler and full changes.

### Promoting a release

The nightly workflow always validates one revision of `main` with the full
Linux suite, Lean corpus, macOS matrix and ARM64 proofs. Publishing the
nightly waits for both platforms. Manual test dispatches also run in full
on their respective platforms.

Prepare the version, changelog and Lean manifests on `main` first. Open
a PR from this repository's `main` into `releases`. Both the promotion PR
and its merge group run the full suite regardless of the paths changed.
Fix failures on `main` and promote again. Use a merge commit to preserve
ancestry. Tag the promoted revision for the existing release workflows.

Repository setup is separate from the workflow change. Initialize
`releases` from a fully validated revision containing these workflows.
Require a PR with `required` and `required (macos)` on that branch and
disallow direct pushes. The existing version-tag publishers still respond
to `v*` tags.

## Conventions

- **`spec/` is the canonical contract.** It describes shipped behavior,
  not aspirations. If a change alters user-visible behavior, the spec
  changes in the *same* commit, and the matching `docs/src/` chapter is
  updated alongside it.
- **The substrate is model-checked.** If you touch a concurrent
  primitive in the C runtime, add or update its model under
  [`verification/`](./verification/README.md) — the `genmc` CI job gates
  on it. See [Verification](./docs/src/verification.md) for the
  user-facing overview.
- **The author owns commit cadence.** Open a PR; don't assume direct
  pushes to `main`.

## Bugs, soundness and compatibility

Every defect gets an issue labelled
[`bug`](https://github.com/hale-lang/hale/labels/bug); a memory-safety
or semantic unsoundness (a use-after-free or a race in a program the
checker accepts, a stated law the checker does not enforce) also gets
[`soundness`](https://github.com/hale-lang/hale/labels/soundness). A
change's CHANGELOG fragment declares its breaking changes, and what a
patch or a minor release may break is in
[`STABILITY.md`](./STABILITY.md).

## Picking something up

Open an issue describing what you want to change before a large PR, so
direction can be agreed early. Small, self-contained wins that are
always useful: a new `.hl` program that exercises a real workload for
the fixture corpus, or a thin docs chapter fleshed out. Issues tagged
[`good first issue`](https://github.com/hale-lang/hale/labels/good%20first%20issue)
are scoped to be approachable when they're available.
