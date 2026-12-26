# Verification Guide

Hale verifies ordinary `.hl` programs without a separate specification language, borrow checker, or handwritten proof scripts. You write regular functions, loci, and declarative `claims { }` blocks; the compiler builds one canonical [Application Model](./the-model.md), evaluates every structural rule and claim, and—when asked—emits machine-checkable proof packages that Lean 4 can replay against the model and against selected native (`x86-64`, `ARM64`) or WebAssembly (`wasm32`) artifacts.

For the normative specification of every check and proof rule, see [`spec/verification.md`](https://github.com/hale-lang/hale/blob/main/spec/verification.md).

---

## 1. The Programmer Workflow

Verification scales incrementally from sub-second compile-time checks to independent kernel replay:

```mermaid
flowchart LR
    code["1. Ordinary Hale + claims { }"] --> check["2. hale check / hale verify"]
    check --> model["ApplicationModel + verdicts"]
    model -->|"--lean-derive"| derive["3. Opt-in lemma & induction search"]
    derive -->|"--lean pkg --check-lean pkg"| lean["4. Optional Lean 4 replay"]
    code -->|"hale build"| bin["Native (x86-64 / ARM64) or Wasm32"]
    bin -->|"--lean-artifact"| lean
    lean -->|"hale ingest-lean --package"| audit["5. Dependency & term audit"]
```

| Stage | Command | What It Checks |
|---|---|---|
| **1. Fast static check** | `hale check <seed>` | Typechecking, bus/placement rules, arena escape survey, `@effects` / `@budget` contracts, `@sealed` / `std::secret` confinement, and `claims { }` evaluation. Warnings are advisory. |
| **2. Strict CI gate** | `hale verify <seed>` | Same single-model check, except **every** finding or warning fails the exit code. |
| **3. Deeper proof synthesis** | `hale verify <seed> --lean-derive` | Opts into bounded algebraic normalization, guarded signed-word intervals, structural induction, and forward/backward intermediate lemma synthesis (`hale build --lean-derive` / `hale run --lean-derive` also accept the flag). |
| **4. Diagnose open proofs** | `hale verify <seed> --json` | Emits machine-readable diagnostics (`proof.kind`, `proof.obligation`, `proof.assumptions`, `proof.budgets`, `proof.unsupported`) when a claim cannot yet be closed. |
| **5. Export & check in Lean** | `hale verify <seed> --lean pkg [--lean-derive] --check-lean pkg` | Writes a self-contained Lean 4 package (`pkg/`) and runs `lake build` under the pinned `lean-toolchain` to verify every emitted theorem at the kernel level. `--lean-check pkg` verifies byte-for-byte freshness in CI. |
| **6. Check linked code** | `hale build <seed> [-o app \| --target wasm32 -o app.wasm]`<br>`hale verify <seed> [--target wasm32] --lean pkg --lean-derive --lean-artifact <app> --check-lean pkg` | Decodes the linked ELF, Mach-O, or Wasm binary into `Artifact.lean` and proves that supported functions, methods, array routines, or closed commands preserve their source claims. |
| **7. Audit & independent replay** | `hale ingest-lean --fold-imports --package pkg [--artifact <app>] -o audit`<br>`hale verify audit/main.hl` | Audits the compiled Lean dependency cone against trust policies (`no_sorry`, `no_custom_axiom`, `no_native_decide`, `no_unsafe`, `no_hole`) and summarizes model vs. linked coverage in `audit/coverage.json`. Exported terms can also be replayed via `leanchecker` and `lean4lean`. |

Verification **composes across partially verified systems**: if one function uses an unsupported construct or external `@ffi("c")` call, only claims that depend on that behavior remain open (`uncertified` or `model_only_ordinals`). Independent architecture, state, error-bound, and sibling-function guarantees continue to check.

---

## 2. How the Application Model Grounds Every Check

Rather than running ad-hoc AST lints, the compiler frontend derives a single relational **`ApplicationModel`** ([The Application Model](./the-model.md)):

- **One authoritative derivation (`I7`):** Loci, parent-child ownership, syntactic call sites, bus publish/subscribe wires, thread placements, transitive effect masks, transition-system steps (`Sys`), and typed function/method projections are produced once and shared by `hale check`, `DispatchPlan` codegen, `.hale.topology` snapshots, and `--lean` proof packages.
- **Explicit analysis horizons (`I8`):** Where static analysis hits an opaque boundary—an unresolved function-pointer call, an untyped receiver, a computed bus subject, or a locus spawned dynamically outside `main locus`—the model records an explicit **`Hole`** row naming the hidden relations (`CALLS`, `EFFECTS`, `COSTS`) alongside positive **`Capability`** rows for closed tables. Unresolved code never silently passes a negative law.

---

## 3. Verdicts, Assumptions, and Trust Boundaries

### The Four Verdicts

Every claim and lowered `@effects` / `@budget` contract evaluates to one of four verdicts (`violated`, `uncertified`, and `invalid` all fail `hale check` and `hale verify`):

| Verdict | Meaning | What the Compiler Reports |
|---|---|---|
| `holds` | Proved over a complete, hole-free slice of the model. | Passes build; eligible for a theorem `c_<ordinal>` in `Proofs.lean`. |
| `violated` | Refuted by a concrete path, state transition, or input assignment. | Prints the minimal witness path (`->` calls, `-(publishes "T")->` bus hops) or concrete counterexample values/schedule. |
| `uncertified` | Well-formed claim, but an analysis `Hole`, unsupported operation, or exhausted search budget prevented proof. | Reports the blocking `Hole` site or `proof.*` obligation/budget breakdown (`not_emitted` in `MANIFEST.json`). |
| `invalid` | Malformed law or group (unknown member, type mismatch, or vacuous empty group without `may_be_empty`). | Points to the offending declaration with a did-you-mean or vacuity hint. |

### Assumptions and What Remains Trusted

Hale separates **unconditional theorems**, **conditional theorems with explicit premises**, and **trusted boundaries**:

1. **Unconditional model theorems** prove a property over all 64-bit `BitVec 64` inputs, all finite inductive trees/streams, or all modeled graph paths/transitions (`c_<n>` in `Proofs.lean`, plus `derivation_checked` and `c_<n>_runs` in `Derivation.lean`).
2. **Conditional adapter & target theorems** state their exact external hypotheses in `MANIFEST.json` (`requires`, `host`, `external_transfers`, `sequence_bounds[].byte_output`). Common premises include:
   - *Memory & lifetime:* live caller arena, non-wrapping byte extents (`base.toNat + 8 * N <= 2^64`), disjointness from the stack frame and read-only inputs, and non-interfering runtime arena routines.
   - *External stores, devices & hosts:* `Implements` / `ReportsWith` / `Routes` for durable repositories and queues, write-frame confinement on `@ffi("c")` accelerator fallback, uniform RNG draws for Monte Carlo convergence, and faithful host `puts` / `printf` line formatting.
3. **Trusted computing base:**
   - **Frontend extraction:** Lean checks proofs over the `Model.lean` tables and typed expression projections emitted by Hale; extracting `ApplicationModel` from `.hl` source is trusted (mitigated by lowering round-trip checks and differential corpus testing in `crates/hale-cli/tests/lean_differential.rs`).
   - **`HaleCore` & kernel:** The shared Lean definitions in `lean/HaleCore` (such as `check_sound` and `FCert.sound`) and the Lean kernel itself (independently replayable with `leanchecker` and `lean4lean`).
   - **Binary loader & runtime primitives:** Symbol/section metadata in unstripped ELF, Mach-O, or validated Wasm32 modules, OS image loading, hardware timing, and unverified C/Wasm runtime primitives (`lotus` allocator core, I/O syscalls). Linked proofs on `main` use `"evidence": "instruction-semantics"` (decoding instructions into semantics, never matching brittle byte templates).

---

## 4. Verification Across Five Applications

The verification suite in [`tests/lean/verification/`](https://github.com/hale-lang/hale/tree/main/tests/lean/verification) exercises one shared compiler proof pipeline across five representative application domains (plus foundational topology and temporal claims). Every command below runs against landed code on `main`:

```sh
# 1. Stateful repository service & keyed bus sessions
hale verify tests/lean/verification/settings.hl --lean settings-pkg --lean-derive --check-lean settings-pkg
hale verify tests/lean/verification/session_keys.hl --lean session-pkg --lean-derive --check-lean session-pkg

# 2. Expression compiler (recursive AST -> stack bytecode + linked binary/Wasm command)
hale build tests/lean/verification/expression.hl -o target/expr
hale verify tests/lean/verification/expression.hl --lean expr-pkg --lean-derive \
  --lean-artifact target/expr --check-lean expr-pkg

# 3. DEFLATE / zlib compression (multi-block frames, sliding window, overlapping copies, Wasm stream workers)
hale verify tests/lean/verification/zlib.hl --lean zlib-pkg --lean-derive --check-lean zlib-pkg
hale verify tests/lean/verification/sliding_window.hl --lean win-pkg --lean-derive --check-lean win-pkg
hale build tests/lean/verification/literal_run.hl --target wasm32 -o target/literals.wasm
hale verify tests/lean/verification/literal_run.hl --target wasm32 --lean lit-wasm --lean-derive \
  --lean-artifact target/literals.wasm --check-lean lit-wasm

# 4. Ray tracer (Monte Carlo expectations, multi-worker crew schedules, linked P2 renderer)
hale verify tests/lean/verification/ray_crew.hl --lean crew-pkg --lean-derive --check-lean crew-pkg
hale build tests/lean/verification/rays.hl -o target/rays
hale verify tests/lean/verification/rays.hl --lean rays-pkg --lean-derive \
  --lean-artifact target/rays --check-lean rays-pkg

# 5. Quantized inference (signed error intervals, multi-stage pipelines, @ffi fallback, linked arrays)
hale verify tests/lean/verification/rounded_layer.hl --lean layer-pkg --lean-derive --check-lean layer-pkg
hale verify tests/lean/verification/accelerated_classifier.hl --lean accel-pkg --lean-derive --check-lean accel-pkg
hale build tests/lean/verification/settlement.hl --target-cpu portable -o target/settlement
hale verify tests/lean/verification/settlement.hl --lean settle-pkg --lean-derive \
  --lean-artifact target/settlement --check-lean settle-pkg
```

### Coverage Table: Model Proofs, Linked Evidence, and Open Gaps

| Domain & Examples | Model Proofs (`hale verify [--lean-derive]`) | Linked Evidence (`--lean-artifact` on `x86-64` / `ARM64` & `wasm32`) | Open Gaps & Explicit Assumptions |
|---|---|---|---|
| **Architecture, Data-Flow & Temporal**<br>`pilot.hl`, `families.hl`, `logging.hl`, `watch.hl` | `forbid reaches` (`via`, `during`, `avoiding`), `only edges`, `bound`, `require subscribes/publishes/sealed/listens/attributed/separate_domains/no_silent_loss`, `forbid builds/flows`, `cover`, `count`, temporal `always`/`before`/`forbid concurrent`/`eventually`/`conserves`; `derivation_checked` & `c_<n>_runs`. | `c_<n>_bytes` reachability isolation on retained native functions (`ordinary.hl`, `normalize.hl`) and `wasm32-env-notify-v1` exports (`quote.hl`). | Built-in `@budget` dimensions, imported-main flow laws, and non-integer key filters stay in `not_emitted`; indirect calls / computed subjects without static resolution fail closed (`uncertified`). |
| **1. Stateful Service & Keyed Sessions**<br>`settings.hl`, `store.hl`, `lease.hl`, `session.hl`, `session_keys.hl` | Receiver `ensures`/`preserves`/`invariant` (with automatic parent/child & `bounded`-list invariant inference), `linearizable`, `@idempotent` & inferred retry (`lost_retry_F`, `private_history_F`, `failure_theorem`), and `exactly_once(..., session)` over arbitrary key interleavings (plus recovery counterexamples). | `handles_N` / `repeats_N` / `c_N_method_M_linked` (`HaleTrace.Upholds` & payload-free fallible `HaleTrace.Sends`) across repository, seam, and API handler (`settings.hl`, `store.hl`, `record.hl`); Wasm paired `caller_segments`; native & Wasm `keyed-handler` `c_0_runs` (`session.hl`) and Wasm `keyed-sender` (`retry.hl`). | Standalone methods returning multi-field records (`Store::create`/`put`), payload-carrying error enums, and non-inlined parent-to-child fallible calls (`lease.hl`) are `open` at the linked layer. Assumes serialized live receiver access; durable crash recovery requires external store/queue contracts. |
| **2. Expression Compiler**<br>`expression.hl`, `stop_sheet.hl`, `freight.hl` | Structural induction (`induction_`) over all finite `Expr` trees with continuation/stack generalization (`compiled` refines `interpret`), 6-function `c_0_projection`, `c_0_command`, universal `c_0_outcome` substitution, and `word_transfers`. | `command_checked` & `command_prints` on `x86-64`, `ARM64`, and `wasm32`: decodes arena-allocated ASTs and `returned_values` lists, follows linked loops/calls against `command_calls`, checks assertions, and proves exit `0` + printed word. | Linked command proof covers the concrete `main` input; universal equivalence for *all* finite expressions stays a model theorem (`model_only_ordinals`). Trusts runtime arena allocator, assertion counter, and host decimal `printf`. |
| **3. zlib / DEFLATE Compression**<br>`zlib.hl`, `dynamic_block.hl`, `sliding_window.hl`, `overlap_codec.hl`, `rfc_tables.hl`, `window_reading.hl`, `literal_run.hl`, `stored.hl`, `history.hl` | Universal scalar vs. streaming equivalence across stored, fixed, and dynamic Huffman blocks; negotiated `256..=32768` sliding window & single-pass online Adler-32 (`inflateSinglePass`); periodic overlapping matches (`length > distance`) & `compactOverlap` round trips; exact malformed-input precedence; output length & byte-fit (`c_N_capacity_bytes` / `Ready`). | Universal `HaleWord.bits_agree` (`lengths.hl` on native & Wasm), native `.rodata` table & finite-bit proofs (`rfc_tables.hl`, `tariff.hl`), native guarded overlapping buffer loops (`berths.hl`, `pattern_fill.hl`), Wasm32 universal `recursive-image` / `composed-recursive-image` / `recursive-scalar` / `initialized-recursive-image` stream workers & window lookups (`fixed_stream.hl`, `length_stream.hl`, `window_reading.hl`, `literal_run.hl`, `stored.hl`, `history.hl`), and closed-command frame runs. | Universal multi-block `zlib.hl` / `inflateSinglePass` claims remain model-only (`model_only_ordinals`); linked full-frame runs check concrete `main` frames (native whole-frame replay takes 2k–25k steps). Wasm linked stream & window-query proofs cover retained component workers under live immutable copy/arena premises, leaving caller entry selection and physical output-buffer writes open; `FDICT` payloads are outside the profile. |
| **4. Ray Tracer**<br>`rays.hl`, `ray_crew.hl`, `claim_crew.hl` | Pixel/ray `refines` & `ensures` bounds, overflow-free chunk capacity, Monte Carlo expectation/MSE/convergence, 3D depth-slab occlusion & camera reconstruction, `HaleIR.Sampling.Close` tolerance transfer, 323-call I/O trace, schedule-independent multi-worker bus rendering (`c_0_sampling_0_crew`), and binary64 `HaleRound` / `HaleRaster.Numeric` contract. | Native (`x86-64`, `ARM64`) and `wasm32` `command_rendered` on `rays.hl`: checks startup, P2 header, `8x8` loop backedges, decomposition into 4 `lotus_rand_next_int(4)` summands per cell matching `reference` across all 64 cells × 4 draws, line output, and exit `0`, plus `_bytes` word proofs. | Linked `command_rendered` is single-threaded integer-only (`coverage.open_command` on float, SIMD, or threads): no binary/Wasm reader extracts `HaleRaster.Numeric` float shades yet, and `ray_crew.hl` multi-worker proofs are model-only. RNG uniformity, atomic `puts`/`printf`, and bus delivery liveness are explicit assumptions. |
| **5. Quantized Inference**<br>`quantized.hl`, `weights.hl`, `packed_weights.hl`, `layer.hl`, `rounded_layer.hl`, `spectral_filter_bank.hl`, `accelerated_classifier.hl`, `mapped_acoustic_beamformer.hl`, `simd_subband_gate.hl`, `settlement.hl` | Wrapping-safe 64-bit signed quantization error bounds, bilinear/shift/clamp composition, sum reassociation, fixed-array `bounds_F` / `store_F` / `bytes_F` / `execution_F`, multi-call `trajectory_*` frames, read-only memory-mapped weights (`HaleIR.Buffer.Mapped`), and two-stage `pipeline_P` / `@ffi("c")` NPU fallback (`pipeline_accel_P`) with unconditional Stage-2 `[0, 255]` saturation. | Scalar/packed-word `_bytes` refinement (`quantized.hl`, `dither.hl`), native (`x86-64`, `ARM64`) & `wasm32` `carries_F` under `artifact.buffers` (`settlement.hl`, guarded loop copies, 2-/4-word vector moves in `conveyor.hl`), and `HaleTrace.Quantized.LinkedRun` with `storesOnly` output-port write confinement across native 64-bit lane SIMD (`x86-64` SSE2/SSE4.1/AVX2, `ARM64` NEON) and `wasm32` (`WasmLinked`) preserving quantized transfer bounds, `PROT_READ` mapped-weight spans, two-stage pipelines, and `@ffi("c")` fallback/saturation. | Sub-64-bit packed SIMD lane arithmetic (int8 MACs, AVX-512, Wasm `v128` SIMD) and LLVM `memcpy`/`memset`-lowered loops remain open at the linked layer. Unseparated aliasing two-stage wrappers require conditional `pipeline_P`; `@ffi("c")` device behavior and C / Python `ctypes` mapped-weight lifetimes are host contracts. |

---

## 5. Default Compile-Time & Runtime Substrate Guarantees

Even before you write a `claims { }` block, `hale check` enforces structural ownership, bus/placement safety, memory bounds, and secret confinement, backed by runtime `closure` invariants and GenMC model-checked C11 concurrency primitives.

### Ownership, Bus Topology, and Concurrency Checks

A child locus can borrow storage from a live parent because teardown cascades depth-first before releasing the parent's arena; bus messages outlive publishers through independent payload copies (`lean/HaleCore/Language/Ownership.lean`). `hale check` enforces the static conditions these proofs rely on:

| Category | Check | Severity | Condition Flagged |
|---|---|---|---|
| **Bus & Ownership** | Subject type mismatch | Error | Two declarations or bindings disagree on a topic's payload type |
| **Bus & Ownership** | Intra-locus re-entrant publish | Error | Direct synchronous self-publish cycle with no queued hop |
| **Bus & Ownership** | No locus-return | Error | A locus method returns a managed locus value (single-tree ownership / CQRS) |
| **Bus & Ownership** | Codec purity | Error | A bus codec's `encode`/`decode` reaches `syscall`, `block`, or `publish` |
| **Bus & Ownership** | `ring_layout` conformance | Error | Foreign shared-memory ring layout has overlapping fields or invalid offsets |
| **Bus & Ownership** | Orphan topic / queue cycle / unthrottled publish | Warning | Closed-world topic lacks a publisher or subscriber; cross-locus pub/sub spin cycle; unbounded publish loop with no yield/blocking gate |
| **Placement** | Dead bus receiver | Error | Non-`main` cooperative locus subscribes to a topic *and* blocks in `run()` |
| **Placement** | Nested long-running child | Error | Non-`main` locus with work holds a `params` child whose `run()` is long-running |
| **Placement** | Unowned subscriber locus | Error | Bus subscriber instantiated in a handler without being `accept`ed on all paths |
| **Placement** | Blocking / starvation / dropped scope-local delivery | Warning | Blocking I/O on a non-`async_io` cooperative pool; multiple non-terminating `run()` loops on one pool; scope-local subscriber dissolved before delivery |

### Arena Memory-Bound Proofs & Hard Ceilings

On any program with a long-running `run()` loop or bus handler, `hale check` surveys the call graph (including imported seeds and `std::*` bodies) for allocations that escape into a long-lived arena across iterations:

- **Proven bounded automatically:** ranked bounded loops (`while i < N`), temporaries confined to a locus method's per-call scratch region or a non-recursive scratch-local free function, and whole-field replacements (`self.last = "seen " + id`, which retires and reuses the prior field block, whereas `self.log = self.log + line` grows and is flagged).
- **Annotations & inspection:** tag intentional domain-bounded growth with `@bounded_by(record)` (or `@unbounded`), inspect summaries with `--dump-alloc-summary` and `--report-unbounded-use`, and enforce hard compile-time ceilings with [`@budget(alloc_per_call = N)`](./effects.md) (`N = 0` certifies zero-allocation hot paths) or `--check-resource-budget budget.toml`.

<a id="5-secret-confinement-sealed--stdsecret"></a>

### Secret Confinement (`@sealed` & `std::secret`)

Hale enforces secret safety through **state confinement** (`@sealed`), **effect classification** (`secret_use`), and **single-statement wire reveal rules** rather than heuristic taint tracking:

- **`@sealed` loci:** Annotating a locus `@sealed` makes its `params` private to its own methods (discover candidates with `hale check --sealable` and enforce across groups with `require sealed(all vaults);`).
- **`std::secret::Signer` & `std::secret::Credential`:** Load secret material by *source name* (`env_var`, `file`, or `vault`) directly into a sealed container. Export environment secret dependencies with `hale check --dump-requirements` ([Declared Secrets](./dna/skin.md#declared-secrets)).

| Operation | Confinement Rule |
|---|---|
| `Signer.sign(bytes)`, `cred.fingerprint()`, `cred.sign_ed25519(m)`, `cred.sign_hybrid(m)` | Safe operations (`@effects(is: {secret_use})`); raw secret bytes never leave the locus. |
| `cred.matches(candidate)` | Constant-time full-value comparison (`==` and slice checks are refused). |
| `cred.write_private(path)` | Writes to a `0600` file in a private directory without exposing bytes to caller code. |
| `cred.reveal()` / `cred.reveal_text()` | **Single-statement wire rule:** Valid only inside a locus method and consumed in the *same statement* by an outbound wire payload (HTTP `body` or `headers`, never `url`), `matches`, or a `@secret` parameter via pure value transforms (`+`, hex/base64/URL/JSON encoding, SHA-2 / HMAC). Cannot be bound to `let`, branched on, stored, logged, or returned. |

### Runtime State Invariants (`closure`) and Substrate Model-Checking (GenMC)

- **Runtime `closure` invariants:** Any locus can declare continuous state invariants (`closure balanced { self.debits ~~ self.credits within 0.01d; }`) checked across lifecycle transitions or triggered inline via `violate`, transitioning immediately to `drain` and bubbling to the parent's `on_failure` policy ([Supervision & Structural Failure](./services/failure.md)).
- **GenMC C11 substrate verification:** Core cross-thread atomics in the C runtime (`lotus`)—lock-free hashmap `enter`/`drain`/`grow`, hashmap iteration (`-sc`), pinned mailboxes, cooperative pool queues, bus queues, arena subregion freelists, and failure cascades—are checked exhaustively across legal memory-model interleavings by [GenMC](https://github.com/MPI-SWS/genmc) in CI, each paired with a negative control. Models are hand-maintained transcriptions verifying safety/assertions (see [`verification/README.md`](https://github.com/hale-lang/hale/blob/main/verification/README.md) for current release-acquire audit notes on hashmap iteration; teardown liveness is covered by deadline, lifecycle-trace, and ASan suites).

---

## Where to Go Next

- **[The Application Model](./the-model.md)** — How `ApplicationModel`, `Hole`s, `Capability` rows, and quantitative scenarios are derived (`hale model dump`).
- **[Effect Contracts & Resource Budgets](./effects.md)** — Function- and phase-level `@effects`, `@no_block`, `@deterministic`, and `@budget`.
- **[Claims & Compiler-Generated Proofs](./claims.md)** — Full syntax, semantics, and compiler proof strategies for architectural, temporal, functional, stateful, and session claims, plus constitutions and `.hale.topology` snapshots.
- **[Linked Preservation & Lean Replay](./claims-as-theorems.md)** — Exporting Lean 4 theorem packages, preserving claims onto native and Wasm binaries (`--lean-artifact`), auditing dependencies (`hale ingest-lean`), and replaying proof terms independently.
