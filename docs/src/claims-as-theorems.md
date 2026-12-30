# Linked Preservation & Optional Lean Replay

`hale verify` checks every claim directly inside the compiler. When you want **independent kernel confirmation**, **linked native (`x86-64`, `ARM64`) or WebAssembly (`wasm32`) code verification**, or **dependency and axiom audits**, Hale emits a self-contained **Lean 4 proof package**: the [Application Model](./the-model.md) as a definition, every certified claim as a theorem, and compiler-generated proof terms that Lean checks without trusting the solver that found them.

For the end-to-end programmer workflow and the five-application coverage matrix, start with the [Verification Guide](./verification.md).

---

## 1. Exporting and Checking a Lean Package

### Core CLI Commands

```sh
# 1. Emit a Lean 4 package for a program's claims
hale verify shop.hl --lean shop.lean

# 2. Verify in CI that a committed package matches the current Hale source byte-for-byte
hale verify shop.hl --lean-check shop.lean

# 3. Opt into deeper induction/lemma synthesis and check every theorem with `lake build`
hale verify shop.hl --lean shop.lean --lean-derive --check-lean shop.lean

# 4. Build an executable or Wasm module and bind claims to the linked instructions
hale build shop.hl --target-cpu portable -o target/shop
hale verify shop.hl --lean shop.lean --lean-derive --lean-artifact target/shop --check-lean shop.lean
```

- `--lean <dir>` writes (or overwrites) the package; violated or uncertified claims still produce a package where those ordinals appear under `MANIFEST.json`'s `not_emitted` array with their verdict and `proof.*` diagnostics.
- `--lean-check <dir>` regenerates the package in memory and rejects any byte difference or stray file (the same CI freshness contract as `hale fmt --check`).
- `--check-lean <dir>` verifies that `shape_hash`, `law_digest`, `inputs_digest`, and every file SHA-256 in `MANIFEST.json` match the current source, invokes `lake build` under the pinned `lean-toolchain` (exiting `2` if `lake`/`elan` is absent), and reports any kernel refusal or heartbeat exhaustion **at the claim's line in `.hl` source**.

### Publishing a closed command

For a structural refinement that returns an `Int`, use its zero-based
claim ordinal to gate publication on the linked command proof.

```sh
hale build tests/lean/verification/expression.hl --verified-command 0 -o expr
hale build tests/lean/verification/expression.hl --target wasm32 --verified-command 0 -o expr.wasm
```

Both builds check that `main` prints the signed result of `interpret(t)`
followed by a newline and returns zero, subject to the runtime and host
contracts reported by the build. The compiler checks the final file,
audits the proof dependencies and runs both independent replayers
before replacing the output. This requires the pinned Lean toolchain
with `leanexport`, `leanchecker` and `lean4lean`. The proof covers this
invocation. The theorem for all expression trees remains a model theorem.

### What the Package Contains

```text
shop.lean/
  lean-toolchain            Pinned Lean 4 toolchain version
  lakefile.toml             Two Lake libraries: HaleCore and the program's proofs
  HaleCore.lean, HaleCore/  Shared verified checkers, operational semantics & domain theories
  Model.lean                def model_<n> : Model := { ... }  (per-claim slices + shared tables)
  Claims.lean               def claim_<n> : Claim := ...      (certified law rows)
  Certs.lean                def cert_<n>  : Cert  := ...      (compiler-emitted certificates)
  HaleEquations<N>.lean     optional numbered modules for large sets of equations and call proofs
  Proofs.lean               theorem c_<n> : ...               (model, functional, inductive & buffer theorems)
  Lower.lean, Derivation.lean
                            (--lean-derive) lower site rows, `derivation_checked`, and `c_<n>_runs`
  Artifact.lean             (--lean-artifact) embedded binary/Wasm bytes & instruction-semantics theorems
  Main.lean                 Entrypoint module importing all generated proofs + readable `HaleClaims` aliases
  MANIFEST.json             Digests (`shape_hash`, `law_digest`, `core_version`), theorem <-> claim map,
                            assumptions (`requires`, `host`), linked bindings, and `not_emitted` reasons
```

### Reading Human-Named Theorems in Lean

Alongside ordinal theorems (`c_0`, `c_1`, ...), `Main.lean` exposes source-named aliases under `HaleClaims` and transparent `BitVec 64` projections under `HaleFunctions` (for example, on `tests/lean/verification/contracts.hl` or `tests/lean/regressions/wasm-runtime-keys.hl`):

```lean
import Main
#check HaleClaims.Demo.bounds
#print HaleFunctions.larger
#check HaleClaims.Demo.once   -- HaleHistory.Keyed.Checked HaleSessionRules.Requests.Replies.id.session
```

Each public alias assigns `c_<n>` directly, so Lean's kernel verifies definitional equality between the readable statement and the underlying ordinal theorem (falling back to the ordinal's exact type with a doc comment whenever source names cannot represent it faithfully).

<a id="who-is-trusted"></a>

## Who is trusted

1. **Trusted extraction, untrusted search:** The compiler extracts `ApplicationModel` rows and typed expression projections from `.hl` source. Lean never trusts Hale's proof search or static analysis verdicts: for graph claims, `HaleCore`'s `check_sound` theorem proves once that `check claim model cert = true` implies the claim's denotation, and `Proofs.lean` discharges `check ... = true` by `decide +kernel`.
2. **Re-derived edges & operational runs (`--lean-derive`):** `Lower.lean` and `Derivation.lean` emit the underlying typed call sites, publish/subscribe wires, and bindings, proving `derivation_checked : derivationOk lower full = true` (re-deriving the bus graph, wire overlaps, and direct calls in the kernel while counting carried interface/stdlib edges in `MANIFEST.json`). Over `HaleCore.Semantics`, `forbidReaches_semantics` and `c_<n>_runs` lift graph exclusions (`forbid reaches`, `only edges`, `@effects(causes: ...)`) from static model slices to reachable runtime frames and queued messages (see `derivation.runs_skipped` when an execution proof exceeds budget; lifecycle hooks, failure handlers, lowering, and C/Wasm runtime internals lie outside `HaleCore.Semantics`).
3. **Round-trip & corpus gates:** Every emitted claim is formatted back into Hale syntax from its row indices and checked against the lowered law row (`lowering round-trip` in `MANIFEST.json` refuses mismatches). Nightly `scripts/lean-corpus.sh` and `crates/hale-cli/tests/lean_differential.rs` cross-check the entire claim corpus across the generator oracle, compiler, and Lean kernel.

---

<a id="what-is-covered-today"></a>

## 2. What is covered today — Model Theorems

### Architecture, Data-Flow, and Transition-System Proofs

Try the architecture pilot (`tests/lean/pilot/pilot.hl`, `families.hl`, `annotations.hl`, `wide.hl`) and bus/logger derivations (`tests/lean/verification/logging.hl`, `watch.hl`):

```sh
hale verify tests/lean/pilot/pilot.hl --lean target/pilot.lean --check-lean target/pilot.lean
hale verify tests/lean/verification/watch.hl --lean target/watch.lean --lean-derive --check-lean target/watch.lean
```

- **Graph & flow slices:** `forbid reaches` (`via`, `during`, `avoiding`, `effects(...)`), `only edges`, `bound`, `require publishes/subscribes/sealed/attributed/separate_domains/no_silent_loss` (recording static route checks plus `Execution.Journal.honors` runtime delivery contracts), `cover keys` (linear-time interval certificates, checking 4,096 keys in ~1 s on `wide.hl`), `cover topic in seed`, `count`, `@effects(causes:/depends:)`, `groups_defined` (`except`), `require listens` (`listens` table), `forbid builds` (construction closure certificate), and `forbid flows` (per-function input-dependence summaries). Each claim checks over a slice of `Model.lean`. For a `forbid reaches` slice with more than 256 edges, `Proofs.lean` checks the closure certificate in blocks of up to 64 edges. Every selected step from a root or member must lead to a certified member unless the claim explicitly avoids that destination. The final theorem checks the original claim and certificate.
- **Composing exclusion certificates:** `HaleCore.Composition.compose?` (`lean/HaleCore/Language/Substitution.lean`, exercised by `scripts/check-composition.sh`) joins per-component `(model_i, claim_i, cert_i)` exclusion certificates across bindings without re-running Hale.

<a id="the-transition-system"></a>

### The transition system

Temporal claims (`require always`, `require before`, `forbid concurrent`, `require eventually ... under fair(G) decreases V`, `require conserves`) compile to `HaleCore.Sys` over the model's `transitions` and `runs_under` rows:

- Every birth, `run`, bus delivery, send, surface call, bound arrival, failure handler, and teardown is a guarded counter transition over `published`, `pending`, `delivered`, `owed`, `born`, `ran`, `ended`, and `spawned` (abstracting away payloads, queue order, and field values; sends are distinct steps so concurrent interleavings between sends are modeled).
- Certificates are pure linear-arithmetic multipliers checked coefficient-by-coefficient by `FCert.sound` in `HaleCore` (safety inductive steps, fair ranking descent, and conservation bounds).

<a id="value-and-control-proofs"></a>

### Value, Quantity, Index, and Routine Proofs

```sh
hale verify tests/lean/verification/values.hl --lean target/values.lean --lean-derive --check-lean target/values.lean
hale verify tests/lean/verification/denominations.hl --lean target/amounts --lean-derive --check-lean target/amounts
hale verify tests/lean/verification/escrow_settlement.hl --lean target/escrow --lean-derive --check-lean target/escrow
hale verify tests/lean/verification/positions.hl --lean target/offsets --lean-derive --check-lean target/offsets
hale verify tests/lean/verification/routines.hl --lean target/routines --lean-derive --check-lean target/routines
```

- **Words, bits, algebra & quantities:** `Proofs.lean` states un-normalized `BitVec 64` obligations (`HaleIR.Refines`, Boolean `HaleIR.Bits.checked` / `HaleIR.Bits.masked` bit-field proofs in `lengths.hl`, `fixed_codes.hl`, `tariff.hl`, and `HaleIR.Algebra` ring/no-underflow/odd-multiplier/loop-accumulation `HaleControl.repeatAdd` proofs in `diagnostics.hl`, `clipping.hl`, `escrow_settlement.hl`, `spatial_telemetry.hl`, `denominations.hl`).
- **Mathematical indices (`Nat` & `Fin n`):** `positions.hl` and `finite_positions.hl` prove unbounded buffer-index bounds and mirror symmetries (`Fin.rev`) over `Nat` without wrapping overflow.
- **Checked imported helpers.** An integer helper can carry `@deterministic @no_syscall`. If the caller branches on its returned status, `--lean-derive` follows the decision inside the imported body to prove bounds on the result. Effects are checked separately. An unsupported operation in either branch blocks that projection even for a constant flag.
- **Inlined routine projections:** `routines.hl` and `qualified_calls/main.hl` emit `projection_`, `execution_`, `substitution_`, `replaces_` (`inCaller`), and `--lean-derive` `calls_` theorems tying multi-call pure routines to resolved caller–callee edges.

<a id="inferring-supporting-invariants"></a>

### Inferring supporting invariants, repository retries, and keyed sessions (Application 1)

```sh
hale verify tests/lean/verification/delivery.hl --lean target/delivery --lean-derive --check-lean target/delivery
hale verify tests/lean/verification/settings.hl --lean target/store --lean-derive --check-lean target/store
hale verify tests/lean/verification/session_keys.hl --lean target/worker --lean-derive --check-lean target/worker
```

- **Supporting invariant saturation:** When proving `require invariant(all G, P)`, Hale computes an inductive strengthening over constructors and writes (`saturation.states` and `saturation.strengthened` in `MANIFEST.json`), inferring cross-field bounds (`delivery.hl`), parent-to-child ordering (`0 <= probe.peak` and `observed <= probe.peak` in `gauge.hl`), repository capacity (`store.present <= capacity` in `lease.hl`), and `bounded` list lengths (`source.samples.count() <= limit` in `catalog.hl`, `lists.hl`).
- **Repository retries, seams & lost acknowledgements (`settings.hl`, `thermostat.hl`, `reservations.hl`, `list_commit.hl`):** `MANIFEST.json`'s `idempotency`, `inferred_repetition`, and `method_projections` record:
  - `projection_theorem` (`writes_<id>` / `execute_<id>`) and `failure_theorem` (guard rejection preserves every receiver field).
  - `retry_view_F`, `functional_retry_F`, and `invocations_F` transferring immediate-retry idempotence from `@repo` operations (`Register::install`) across seams (`Panel::commit`) to API handlers (`Panel::apply`), or directly on stable caller arguments (`direct_repetition` in `holder.hl`).
  - `lost_retry_F`, `private_history_F`, and `functional_history_F` proving that losing an acknowledgement, advancing private host state (`journal_cursor`), and retrying preserves stored state and accounts for ordered reply/event histories under external store contracts (`Implements`, `ReportsWith`, `Routes`).
- **Keyed session histories (`session.hl`, `session_keys.hl`, `stamps.hl`, `identity_session.hl`):** `HaleHistory.Keyed.Checked` proves per-key at-most-once reply publication (`c_N.once`), cross-key non-interference (`c_N.other`), and the exact necessary and sufficient recovery premise (`c_N.recovery`: durable marker + atomic publish-and-mark).

### Recursive Data, Staged Codecs, and Caller Byte Buffers (Applications 2 & 3)

```sh
# Application 2: Expression compiler
hale verify tests/lean/verification/expression.hl --lean target/expr-proof --lean-derive --check-lean target/expr-proof

# Application 3: DEFLATE / zlib frames, RFC tables, sliding windows & overlapping copies
hale verify tests/lean/verification/zlib.hl --lean target/framed --lean-derive --check-lean target/framed
hale verify tests/lean/verification/rfc_tables.hl --lean target/tables --lean-derive --check-lean target/tables
hale verify tests/lean/verification/sliding_window.hl --lean target/window --lean-derive --check-lean target/window
hale verify tests/lean/verification/overlap_codec.hl --lean target/overlap --lean-derive --check-lean target/overlap
hale verify tests/lean/verification/packed_matches.hl --lean target/matches --lean-derive --check-lean target/matches
hale verify tests/lean/verification/packed_stream.hl --lean target/stream --lean-derive --check-lean target/stream
```

- **Inductive projections & command outcomes (`expression.hl`):** Emits `HaleIR.Equations*`, generalized `induction_` theorems over recursive ADTs (up to 32 nested inductive layers; `parcel.hl`), typed call-graph `c_N_projection`, source entry evaluation `c_0_command` (`some 17`, or `none` on failed `std::test::assert`), universal specification substitution `c_0_outcome`, and `word_transfers` connecting pure return values to command output.
- **Shared state across folds.** With `--lean-derive`, the writer and reference in `fee_journal.hl` share a running balance and count. The proof generalizes both and the caller's tax while keeping the fee and reader phase fixed, then specializes to balance 11 and count zero. Swapping the increments preserves the printed sum but changes the receipt. The `exactTrailer` regression in `structural/composed.rs` similarly shares two running sums while holding the fault flag and reader position fixed. An independent recurrence checks all four checksum bytes in network order and detects a changed modulus in the shared helper.
- **Codec induction, staged builders & backward lemma synthesis (`zlib.hl`, `dynamic_block.hl`, `sliding_window.hl`, `overlap_codec.hl`):**
  - `ordered_` (`Nat.repeat` prefix equations in `repeat_runs.hl`), bit-window conditionals (`block_choices.hl`, `report_policy.hl`), tail-preserving builder equations (`fixed_end.hl`, `labels.hl`), strict input-cursor descent (`block_budget.hl`), and counter-indexed `region_` bit-accumulator bounds (`fixed_block.hl`, `stored_ranges.hl`).
  - With `--lean-derive`, `structural_projections[].closure` chains proved `refines` equations forward (`packet_formats.hl`, `scalar_agreement.hl`) and decomposes multi-stage round trips backward into missing intermediate lemmas without requiring bridge claims in `.hl` source (`ledger_stages.hl`, `sensor_pipeline.hl`, `zlib.hl`, `sliding_window.hl`, `overlap_codec.hl`). Search is deterministic and bounded (up to 32 pairs, 16 match attempts, 8 substitutions, cycle-checked).
  - In `sliding_window.hl`, `Makes` in `c_14_projection` carries the original window through every recursive call from `checkedWindowed` to `streamCheckedWindow`. A zero window implies an empty history, even after a copy.
  - With `--lean-derive`, two recursive parsers can compare `(cmf * 256 + (x & 255)) % 31` and `((x & 255) + cmf * 256) % 31` even when the sum wraps. Hale matches every occurrence of each addend and Lean checks equality of the full 64-bit dividends. For `((cmf << 8) | (x & 255)) % 31`, the proof also checks that the fields have no bits in common. All three expressions use signed remainder. Adding another 31 before taking the remainder can change the result at overflow.
  - When a caller supplies a literal register and every recursive step resets it with the same mask, the compiler can also prove agreement restricted to that domain. For example, compare the header above with one that shifts `cmf & 255`. On input `More(8, End())` with phase and `cmf` both set to `-1`, the first parser returns `Missing` and the masked variant returns `Invalid`. With `--lean-derive`, Hale can try constants from branch tests as inputs and report a violation only after evaluating both calls. An induction on `cmf & 255` still proves agreement for the caller that starts at zero. Lean checks the actual arguments at each use.
  - For `inflate` in `zlib.hl`, look for `Initialized_*.reached` in the `boundedFrame` projection. It identifies the call to `prefix(xs, 0, 0)` and proves that every invocation reached from that call carries a header word below 256. The proof checks the initial value, every recursive reset and the range of the dividend before comparing signed and unsigned remainder. Calling `prefix` directly with phase 1 and a negative header word can give different remainders. This source invariant gives a target checker a premise to use only after it establishes the same call path and operands.
  - The window bounds retained history independently of the room available for output. With a positive window, trimming must reserve space for the new head. See `historySpan_` in `c_14_projection`, supporting `reserve_` lemmas in `Proofs.lean` and `c_1_capacity` for `trimLaw` on arbitrary histories. These counts leave allocation success open.
- **Output capacity & caller byte buffers (`stored.hl`, `ledger_bytes.hl`, `plan_ranges.hl`, `sliding_window.hl`):** Bounded stream decoders receive independent element-count theorems (`c_N_capacity` / `c_N_capacity_argK`), memory-adapter contracts (`c_N_capacity_buffer` -> `HaleIR.Structural.Output.publish` under non-wrapping caller span and `Exact` byte bounds), and—when `--lean-derive` proves every emitted element fits `0..=255` (while preserving wider terminal status codes)—unconditional `c_N_capacity_bytes` (`HaleIR.Structural.Output.Ready`, audited as `sequence_bound.word_fit`).
  A direct comparison of two decoders can also recover the output bound when the limiting step runs inside the decoder. For example, `inflate` checks the checksum and delivers the result after calling `windowed`. With `--lean-derive`, Hale checks that each operation keeps a prefix of the bytes it received and that the inner reader gets the original room argument. The final status can still change. If both implementations add one to the room, their agreement alone gives no bound by the original room.
  Look for `sequence_bound.conditional_word_fit.requires` when the caller still owes a byte proof. In `plan_ranges.hl`, an unchecked plan can emit 511. The first two claims therefore require `selected_K` on argument 0. Open that definition under the claim's equation namespace in `Proofs.lean` to see the checks on literals and recursive children. Copy distances keep their full range. The third claim calls `prepare`, which masks the literal and discharges the condition. In `mail_ranges.hl`, `initial` needs both selected fields on argument 0 and a byte on argument 2. Argument 1 remains the unrestricted capacity.
  A Wasm32 claim row with `byte_transfers` also has a `c_N_fF_publish` theorem in `Artifact.lean`. Its first conjunct runs the linked reader. The second lets a caller publish that same result after proving any outstanding input predicates and a fitting destination. For example, the stored-block reader proves byte fit on every input, so its caller only needs to show that the destination fits. It preserves the terminal even when the reader fails after a valid prefix. Physical stores into the caller's buffer remain a backend obligation.
  Inside a transfer, `source_calls` shows where the model invokes the reader. For example, `inflate` in the zlib library calls `readBytes`, which passes the parsed plan to `windowed`. The theorem preserves the enclosing checksum and delivery operations when substituting the reader's result. The linked evidence covers the reader. Follow the path indices in `structural_projection.functions` to identify which surrounding calls still run in the model.
  A call with `prepared` shows how the caller met the reader's byte requirement. For example, `framedBlock` produces byte-valued literals for arbitrary input. The generated `_prepared` theorem uses that guarantee for the parser output at this call. Only destination fit remains for publication of the reader result. A caller supplying its own plan still owes the original literal guarantee.
  If `prepared.delivery` names a theorem, it covers publication after the caller processes the returned bytes. An invalid header can discard the entire payload. A failed checksum can retain the payload and change the terminal. The proof uses the caller's final count and terminal and checks that the bytes form a prefix of the reader's bytes. The enclosing operations still run in the source model.
  A `prepared.frames` row connects linked workers to a separate caller claim. For example, `boundedFrame` checks bit expansion, streaming and inspection at the source arguments for any input and room. The model preserves the exact final result, including bytes delivered on failure. If `parser_call` is present, the linked caller passes both expansion results to the parser in order. The list records the preparation calls. A `selector` checks the last of these calls on every delivery header. It returns a deep copy of the selected child or a fresh terminal. In `boundedFrame` this proves what `compressed` passes on given the header. An `initial_step` also checks how the first preparation worker handles the original input and initial words. It either returns a copied terminal or makes the checked recursive request on the tail. If the row also names a `terminal_return` theorem, an input that ends before the second word has a checked linked header result. When the worker recurses on the empty tail, the proof follows the returned pointer through the caller’s copy. A `guarded_return` can cover a nonempty tail too. Its theorem gives either the linked result or the exact source call named by `deferred`, with the same result in the model. For example, a retained `prefix` checks the two words and returns the copied invalid or preset header on rejection. When both checks pass, the model reaches `split`. If `guarded_return.request` is present, the linked worker also passes the actual remaining input and the computed window to that call. With an empty remainder, the proof follows the returned terminal through both copies. If `guarded_return.complete` is present, the linked worker returns the source header for every input. For `prefix`, this includes a nonempty remainder. The proof follows `split` to the end, checks how each returning call assembles the trailer and copies the nested payload, then checks both caller copies. Without `complete`, the nonempty result remains open. The parser reply remains a separate obligation. If `delivery_worker` is present, the linked worker also proves the tag choice and copy for any supplied result. Read `open` for the remaining Wasm obligations. A fixed command cannot establish the general caller binding.

### Sampled Rendering, Multi-Worker Crews, and Quantized Array Pipelines (Applications 4 & 5)

```sh
# Application 4: Single-stream & multi-worker ray-traced sampling
hale verify tests/lean/verification/rays.hl --lean target/rays --lean-derive --check-lean target/rays
hale verify tests/lean/verification/ray_crew.hl --lean target/crew --lean-derive --check-lean target/crew

# Application 5: Quantized dot products, multi-channel arrays, mapped weights & @ffi fallback
hale verify tests/lean/verification/rounded_layer.hl --lean target/rounded --lean-derive --check-lean target/rounded
hale verify tests/lean/verification/spectral_filter_bank.hl --lean target/bank --lean-derive --check-lean target/bank
hale verify tests/lean/verification/accelerated_classifier.hl --lean target/accel --lean-derive --check-lean target/accel
```

- **Ray-traced sampling & crews (`rays.hl`, `ray_crew.hl`, `claim_crew.hl`):**
  - `c_0_sampling_0` proves unbiased Monte Carlo expectation, exact variance/MSE (`67296 / 4 = 16824` for one 4-ray/pixel frame; `16824 / F` across `F` frames in `_error`, `_frames`, `_recorded`), and `L1`/`L2` convergence under uniform i.i.d. draws (`_marginal`) and overflow-free chunk sums (`_capacity`).
  - `_visibility`, `_depth`, and `_scene` verify discrete orthographic occlusion across disjoint depth slabs (`[1, 11]` and `[12, 22]`, 49 near / 61 far / 146 background rays) and reconstruct `camera_0_0`; `HaleIR.Sampling.Close` transfers numerical tolerances; `HaleRound` and `HaleRaster.Numeric` (`errorsB`) specify binary64 round-to-nearest-even cell shading tolerances.
  - `_output`, `_command`, and `_trace` verify the 323-call single-thread P2 command trace, while `c_0_sampling_0_crew` (`ray_crew.hl`, `claim_crew.hl`) proves that under any interleaving of worker draws, bus sends, and deliveries, the collector prints nothing or the exact reference image for the drawn samples.
- **Quantized inference & multi-stage buffers (`quantized.hl`, `weights.hl`, `packed_weights.hl`, `layer.hl`, `rounded_layer.hl`, `spectral_filter_bank.hl`, `accelerated_classifier.hl`, `mapped_acoustic_beamformer.hl`):**
  - `bounds_F`, `store_F`, `bytes_F` (`HaleMemory.replace` under `base.toNat + 8 * N <= 2^64`), and `execution_F` prove in-bounds fixed-array loads, exact byte updates, untouched neighbor words (even on out-of-order channel writes or partial `unresolved_slots` in `spread.hl`), and multi-call `trajectory_0` / `buffer_calls_0` frame preservation.
  - `mapped_transfer_buffer_F` (`HaleIR.Buffer.Mapped`) separates read-only memory-mapped weight spans from arena/private output buffers; `pipeline_P` (`HaleIR.Buffer.Pipeline.Composed`) composes multi-stage buffers under explicit `Fits` and `Separated` premises; and `pipeline_accel_P` (`composeAcceleratedStage1`) proves that Stage 2's `[0, 255]` output saturation and outer byte frame survive untrusted `@ffi("c")` device writes while nonzero device failure falls back to the exact two-stage error bound.

---

## 3. Native (`x86-64`, `ARM64`) and Wasm (`wasm32`) Linked Preservation

Passing `--lean-artifact <binary-or-wasm>` embeds the compiled artifact into `Artifact.lean`, decodes its instructions (`"evidence": "instruction-semantics"`), and binds supported model claims to the actual machine entrypoints.

### Build Provenance and Target Flags

- **Provenance records:** By default, `MANIFEST.json` records `build.source = "artifact"` from ELF `.comment`, Mach-O `LC_BUILD_VERSION`, or Wasm `producers`. Building with `hale build --build-record src.hl -o app` writes `app.build.json` (target triple, CPU, LTO mode, tool versions, SHA-256), upgraded to `build.source = "sidecar"` when digests match (printed on refusal; carries no proof authority).
- **Portable native code & linkers:** Native proofs require unstripped binaries with LTO off. Pass `--target-cpu portable` on `x86-64` so codegen avoids host-specific AVX-512 instructions; both LLD direct thread-local offsets and system-linker (`HALE_NO_LLD=1`) GOT TLS loads are supported.

### Linked Proof Profiles and Assumptions

| Target Surface | Representative Examples | Generated `Artifact.lean` Theorems | Scope & Explicit `requires` Premises |
|---|---|---|---|
| **Scalar, bit-circuit, finite-bit, `.rodata` table, scratch-loop & string functions** | `ordinary.hl`, `invoice.hl`, `lengths.hl`, `tariff.hl`, `rate_card.hl`, `rfc_tables.hl`, `normalize.hl`, `quote.hl` | `c_N_bytes`, `invoke_F`, `HaleWord.bits_agree`, `HaleWord.finite_agree` (`<= 12` input bits), `pure_F` / `refine_F` / `HaleWord.staged_agree` (`<= 64`-word `.rodata` tables), native `scratch_F`, `c_N_cost` (`step_bound` / `deadline` / `constant_time`), `wasm32-env-notify-v1` export isolation. | Private ABI supports up to `5` `Int` args on `x86-64`, `7` on `ARM64`, `32` on `wasm32` (`relay.hl` leaves wider native callers in `model_only_ordinals`; native `@export` callbacks stay model-only). Assumes live caller arena, preserved `.rodata`/code bytes, and runtime string/subregion contracts; hardware microarchitectural timing is outside `constant_time`. |
| **Locus receivers, `@repo` / `seam` handlers, fallible steps & session wrappers** | `scoreboard.hl`, `ledger.hl`, `packed.hl`, `record.hl`, `methods.hl`, `tally.hl`, `settings.hl`, `store.hl`, `session.hl`, `retry.hl` | `commit_lL_mM`, `owned_lL_mM`, `RealizesUnder` (inlined child locus); `handles_N`, `repeats_N`, `c_N_method_M_linked` (`HaleTrace.Upholds`, payload-free fallible `HaleTrace.Sends`); Wasm `dispatch_scope.entry` & `caller_segments`; `c_0_runs` (`keyed-handler`), Wasm `c_0_serves`, `c_0_abort`, `keyed-sender`, `arenaSlot_runs`. | Live, aligned, non-aliasing receiver/record pointers (`8`-byte native, `4`-byte Wasm32; Boolean bytes `0` or `1` on Wasm), serialized execution, and non-interfering arena setters. Multi-field record-returning standalone methods (`Store::create`/`put`), payload error enums, and non-inlined child fallible calls (`lease.hl`) are `status: "open"`. |
| **Fixed-array `[Int; N]` & quantized routines (`x86-64`, `ARM64`, `wasm32`)** | `settlement.hl`, `conveyor.hl`, `berths.hl`, `pattern_fill.hl`, `shelves.hl`, `simd_subband_gate.hl`, `spectral_filter_bank.hl`, `accelerated_classifier.hl`, `mapped_acoustic_beamformer.hl` | `carries_F` under `artifact.buffers` (caller-aliased pages, native 2-/4-word vector moves & guarded overlapping loops, Wasm32 `WasmArray` + `WasmLinked`) and `HaleTrace.Quantized.LinkedRun` under `artifact.{quantized_transfers,mapped_weights,buffer_pipelines}` (`linked_transfer_buffer_F`, `linked_mapped_transfer_buffer_F`, `linked_mapped_dispatch_O_E_F`, `linked_pipeline_P`, `linked_pipeline_accel_P`) with `storesOnly` output-port write confinement across native 64-bit lane SIMD (`x86-64` SSE2/SSE4.1/AVX2, `ARM64` NEON), `.rodata` loads, intra-image helpers, Wasm32 linear memory, mapped-weight spans, two-stage pipelines, and `@ffi("c")` fallback/saturation. | Live array and `PROT_READ` / `mmap.ACCESS_READ` mapped spans (`output_port_unmapped` across C / Python `ctypes` bindings; `declared_bytes_inside_initial_wasm_memory` on Wasm32) disjoint from the stack frame and untouched by arena helpers, plus Stage-1 `@ffi("c")` write-frame confinement. Loops lowered to `memcpy`/`memset`, sub-64-bit packed lane SIMD arithmetic, AVX-512, and Wasm `v128` SIMD remain `status: "open"`. |
| **Closed `main` commands & sampled P2 renderers (`x86-64`, `ARM64`, `wasm32`)** | `expression.hl`, `stop_sheet.hl`, `freight.hl`, `scoreboard.hl`, `rays.hl`, native compression runs | `command_checked`, `command_prints`, `command_input`, `returned_values` (verifying full returned lists in arena memory before reduction); `command_rendered` (`HaleRaster.Native.read` & Wasm loop/summand decomposition across 64 cells × 4 draws); for cells that compute in binary64, `HaleRaster.Float.Corresponds` over `HaleRaster.Native.readFloat` (ARM64 scalar and two-lane NEON, x86-64 VEX scalar) or, where a Wasm32 `main` keeps f64 locals, `HaleWasm.RasterFloat.readCommand` (an f64 local read as the number its bits hold, the print's guarded `i64.trunc_f64_s` in range on every line): `rays.hl` checked against a build of `rays-shaded.hl`, which keeps its members, prints exactly the integer sweep's lines. | Single fresh `main` run, quiescent runtime (`draining == 0`), successful arena/RNG calls, and faithful `puts`/`printf` decimal line output; a binary64 row adds round-to-nearest-even in the default environment. Proves the concrete `main` input only (universal laws stay in `model_only_ordinals`); packed x86-64 cells and Wasm32 SIMD leave `coverage.open_command`, and workers are the next row. |
| **Commands with several workers (`x86-64`, `ARM64`, `wasm32`)** | `ray_crew.hl`, `claim_crew.hl` | `crew_thread_i` (each pinned thread's entry and `run`, read from the file: its cells, each answer used once, the reference's summand on every answer), `crew_collector` (the handler's sum, count and print), and `command_rendered` (`HaleRaster.Crew.Corresponds`, `observation: any_schedule_sampled_image`): in every order of draws, sends and deliveries the linked crew prints nothing or one image the reference allows. `--lean-artifact` takes the threaded build (`--target-cpu portable`). | `main` starts each named thread once and registers the handler alone under the subject number the workers send to, on a zero collector; a message is delivered at most once and unchanged; the handler takes one at a time; no locus is quarantined or draining; the services leave the words read alone. `main`'s own start code, a thread after its last message, and the delivery of every message are `open`. On `wasm32` (build the same source without its `placement` line) the workers run one after another on the one thread, and `main` up to its first drain is read instead: the workers it starts with their fields, the one handler it registers, and the zeroed collector; that the shadow stack stays above the static data is a premise, and `main` after the drain is `open`. Workers may compute each message's total in binary64 on `x86-64` and `ARM64` (`ray_crew_shaded.hl`, verified against as the linked file of `ray_crew.hl`): each message is read as the rounded sum of its draws' values, scaled and offset, and checked to be the source's integer total on every answer, so the theorems are the integer crew's; the row says `binary64` and adds that the processor rounds as binary64 does. A crew whose sweep has a visibility theorem also carries `rendered_near` and `rendered_shaded` (`HaleIR.Sampling.Fleet.Crew.Near`), for prints whose rounding is not within half a level: in any order every printed cell is within a rounding budget of the exact total that adds an allowance per message (`fleet-numeric.lean`, `fleet-numeric-claims.lean`, on hand-written shades). |
| **Recursive Wasm32 stream workers & scalar window queries (`wasm32`)** | `fixed_stream.hl`, `length_stream.hl`, `calibrated_line.hl`, `window_reading.hl`, `literal_run.hl`, `stored.hl`, `history.hl` | Universal inductive entry proofs (`recursive-image`, `composed-recursive-image`, `recursive-scalar` via `HaleWasm.Heap.Spine.ReadAfter`, `initialized-recursive-image`) across multi-phase readers, shared-register producer/consumer passes, multi-word scalar window lookups on live stream outputs, 13-phase `stored.hl` bounded decoding + capacity, and overlapping `history.hl` copies. | Validated Wasm32 module, retained worker & copier symbols, well-formed live immutable input/intermediate lists, fresh aligned disjoint arena allocations, and sufficient linear memory/stack. Caller selection and physical byte-buffer writes remain separate. |
| **Recursive constructor maps and workers with words (`x86-64`, `ARM64`)** | `score_adjustment.hl`, `tap_gains.hl`, `roster.hl`, `pair_sums.hl`, `stored.hl`, `framed_sums.hl`, `literal_run.hl`, `pair_bits.hl` | `recursive-image` through `HaleNative.Spine.Runs` and `initialized-recursive-image` through `HaleNative.Spine.Processes`: the linked worker and its deep copier, read from their windows in the linked file, build the reference's image of every input, a worker with words from its initial words, and a bounded reader's output within its `room` word, the claim's own `capacity` bound, as on Wasm32. A worker takes up to six words after the arena and the wrapper (in X2–X7 on ARM64, and in RDX, RCX, R8, R9 plus `[RSP+8]` and `[RSP+16]` on System V x86-64). Its steps may take a signed remainder by 65521 or 31 through a high multiply (`SMULH` / `imulq`, `NativeArith.lean` and `NativeArithX86.lean`), and may insert low bits below a shifted word, `(x & k) ^ (y << n)` with `k < 2^n`, written as a bit-field insert on ARM64 and a `leaq` doubling sum on x86-64: `stored.hl`'s `stream`, `framed_sums.hl`'s `frames`, `literal_run.hl`'s `scan`, and `pair_bits.hl`'s `pack` link on both targets. | Linked native file, faithful private symbols, live parent arena, well-formed immutable input, fresh aligned disjoint allocations and sufficient stack. What the arena routines do is not proved. A worker with more than six words, another modulus, a shifted mask, history-carrying stream workers, multi-row and routed rows remain model-only on these targets. |
| **A framed writer read by a worker with words (`x86-64`, `ARM64`)** | `stored.hl` (`corrupt`), the journal controls in `native_prior.rs` | `composed-recursive-image` through `HaleNative.Spine.Folds` and `Processes`: the linked writer (`blocks`), its terminal (`trailer`) and its copier, read from their windows (with verified `.rodata` jump tables on `x86-64` where emitted), build the writer's result from its initial words for every input (`NativeBuilder.lean`, `NativeSpineX86.lean`), and the linked reader (`scan`) reads the member's header on that result to the reference's output. The header and the two calls are the member's code, which its caller row's `frame_n_i_worker` reads: a composition links only where that row is written. Up to six writer words (in X2–X7 on ARM64, and in RDX, RCX, R8, R9 plus `[RSP+8]` and `[RSP+16]` on System V `x86-64`). | As for workers with words. A member the compiler inlined or without its caller row, one whose header a helper it calls out of line builds (`direct`, through `encode`), a writer with more than six words, one with a word the compiler may fold (passed unchanged, the same literal at every call seen), and one that calls out per node remain model-only. |
| **Straight-line callers of recursive members (`x86-64`, `ARM64`)** | `stored.hl`, `literal_run.hl` | `artifact.callers`, `frame_n_i` (`HaleNative.Frame.agrees`): a linked member that opens a subregion, calls source functions, builds constructors and copies its result, each copy by the copier of the value's own family, computes its source body over its callees, for every value of its arguments, whatever the compiler inlined. `frame_n_source_i` ties the body to the claim's equations. A member that calls a bound worker with the binding's words also has `frame_n_i_worker`: its call targets the binding's entry address, and no other linked address is that function. The member may call one worker (`initialized-recursive-image`), or a reader on constructors built over one call of a frame worker (`composed-recursive-image`, as `stored.hl`'s `corrupt` reads what `blocks` writes), with both addresses and both word lists held, and every copier its caller row lists backed by that copier's checked `Runs` reading of its family, taken from one of the claim's own bound entries (`copier_facts`). The row lists every deep copier the claim links, not only those the member calls: a conservative scope, so a composition with any unread copier is not written and its claim stays model-only. The member's parameters are typed by their declared sorts, words and data families. The member's own code must build the header and make both calls: one that calls a one-term helper out of line, as `direct` calls `encode`, stays model-only. A row reduces its member to recursive callees, which stay open, and links no claim. | The hale arena ABI and arena services that succeed as contracted. |

In `tests/lean/verification/window_reading.hl`, the call
`scan(front(xs, room), pos, room)` first copies a prefix and then reads
a position. The compiler checks that the copy uses `room`, even though
`pos` has the same type. The scalar proof follows both arguments on
every child call. It covers the signed position checks, the low twelve
bits of a reading and the −1 result for an invalid position. It assumes
the copy stays live and immutable until the query finishes. The two
entry proofs leave the caller's choice of entries open.

For a retained helper such as `bStep(b, a, x)`, look under `artifact.word_helpers`. Its `word_execution` theorem checks both signed remainders for arbitrary words, including negative inputs. A separate decoder binding must show that the worker supplies the right words.

In `phase_journal.hl`, `artifact.state_updates` includes an `update_execution` theorem. It checks the reset at phase 17, the phase passed to `retain` and the copy of the entire updated journal. Printing the newest reading observes just the head. The theorem assumes a live immutable input and successful arena operations. The enclosing scan needs its own linked proof.

A `stateful-recursive-image` binding composes these steps. For `fusedWindowLaw` in `sliding_window.hl`, the proof starts at `streamCheckedWindow` with empty history, the supplied room, window and expected checksum, and checksum words 1 and 0. On a successful copy it checks the distance and window on all five reads, the history update, the checksum arguments and the emitted byte. It covers missing history, full output and checksum failure. The same proof in `replay_journal.hl` handles a reset at phase 17 and initial scores 6 and 5. Both proofs assume the live lists and resources above. They leave caller initialization open.

With `--lean-derive`, `c_14_capacity` and the binding's `capacity` field bound the output length by the supplied unsigned 64-bit room. Each emission by the one-pass worker consumes one slot for any history and checksum state. Equality with the two-pass reference transfers the bound. A literal can exceed 255, so publishing a byte buffer still requires a range check.

If a module keeps `encode` and `optimized` but drops `read`, the optimized round trip can still hold for every finite input. Look for `literals` under `artifact.partial_groups` in `MANIFEST.json`. The `members` list identifies each checked path and theorem in `Artifact.lean`. The `unbound` list explains why the group stays in `model_only_ordinals`. The same distinction applies to stored lengths in `length_stream.hl` and score passes in `ranked_scores.hl`. A successful command cannot supply a missing path.

In `literal_run.hl`, the `recovered` claim compares a round trip with the normalized input. If the Wasm module retains the writer and reader, look for `returned_bytes` in the binding. The theorem rebuilds the returned value from eight-bit samples and the original terminal. The tag and tail position say how each sample fits into the result. A terminal error code can still exceed 255. This observation concerns the value returned by the worker. Writing it into a caller’s buffer requires separate evidence.

For the fixed-code reader in `fixed_stream.hl`, each prefix produces one token with both a symbol and a width. Encoding and reading `n` literals produces `n + 1` tokens because the encoder appends an end-of-block marker. With `--lean-derive`, look for `map_size` in each structural projection. Its `per_element` and `overhead` count nonterminal constructors. The theorem `c_N_map_size` proves that count for the reference and for every execution of each group member. A retained Wasm path carries the same count alongside its returned image. Each token can contain several fields, so a byte-buffer contract needs separate evidence.

What if the input ends partway through a fixed code? Run `hale verify tests/lean/verification/fixed_prefixes.hl --lean-derive --lean target/prefixes --check-lean target/prefixes`. The `available` claim compares the parser with `dispatch` for every supplied width. A six-bit zero is incomplete. Seven zero bits end the block. With eight bits, an end code leaves one bit for padding or the next block. An eight-bit literal can still be followed by a truncation error.

`Width::Full(x, t)` supplies the low nine bits of `x` in code order and any remaining tape `t`. The imported `prefix` claim in `fixed_lookahead.hl` covers that case. Both claims compare the complete plan, including the suffix and final-block behavior. They share the length helpers and continuation parser.

A program can import both `sliding_window.hl` and `overlap_codec.hl` and compare their readers with `baseline`. Both modules use the same wire helpers. If the combined set of candidate equations overflows, the compiler can retry with those declared alongside the requested comparison. Repeating that comparison in a third module includes its candidates too. If the needed equation lives with a helper, the compiler can also try the files defining the functions called on both sides. Each reader still has to establish the result independently.

In `packed_matches.hl`, `write` puts literals and length/distance pairs directly into octets. To see where the thirteenth bit goes, follow `Symbol::Extended`. If three bits are already present, the pair fills the second octet exactly. If four are present, one bit carries into the next octet. The `packedBits` proof in `Proofs.lean` checks all eight starting positions with an arbitrary carried word.

The separate `bits` claim checks how `symbols` describes each supported overlapping copy. The `payload` and `framed` claims include padding and the checksum. Finally, `streaming` compares the direct writer followed by the scalar reader with the original encoder followed by the single-pass reader. The proof uses the reader equality in reverse at the actual call. Changing only the room passed to one decoder breaks the comparison. The `roundTrip` claim compares the entire returned prefix and terminal with `observed`.

In `packed_stream.hl`, start with `onlineAgreement`. Each reader must return the entire scalar result on the same input and room, even for a malformed frame. The compiler reverses the second equality to compare the readers. Two separate bounds on the length would still allow different bytes or different failures.

Several callers can ask for the same comparisons. During one verification run the compiler can reuse that search. It still checks each caller at its actual operands. For instance, replacing a saved history with the new input can invalidate the caller even when the two packet readers agree.

Then follow `transferred(xs, n)`, which sends the directly packed frame to the unaligned reader. The `readerStep` and `writerStep` claims change one call at a time. The `result` claim compares the complete output with `observed(xs, n)`. For the six bytes `ABABAB`, room for five preserves the prefix `ABABA` and reports a full output. Room for six returns all six and finishes normally. The proof covers arbitrary inputs and room values in the source model. The compiled reader and physical output buffer require separate evidence.

The packed stream regression also changes how the dynamic reader looks up symbols. The same `result` claim now depends on both lookups and their callers. In `Proofs.lean`, an `eq_def` step opens a wrapper at its actual operands. This lets the proof compare the calls inside the wrapper while preserving the guard and the other branch. Recursive calls still need induction.

For an input starting at an octet boundary, `fixed_octets.hl` checks the caller too. The `content` claim reconstructs the entire tape from the window and suffix. The `boundary` claim compares both the window reader and the classifier with `parse(bits(xs), …)` at the fixed-symbol stage. Reversing the next octet starts the code in wire order. The low bit of the following octet completes a nine-bit code and its seven higher bits remain available. These results concern the source equations. Linked loads and writes need separate evidence.

For a block that starts at the first bit of an octet, run `hale verify tests/lean/verification/fixed_blocks.hl --lean-derive --lean target/blocks --check-lean target/blocks`. The first three bits hold the final flag and block type. A fixed code can use five bits from that octet and four from the next. The `contents` claim reconstructs the tape after the header, including any unread suffix. The `symbol` claim compares the classifier with the parser for every final flag.

The `entire` claim compares both readers with `one(bits(xs))` for every finite input. In `Proofs.lean`, look for `congrArg` with the test `(x1 &&& (6#64)) = (2#64)`. The proof replaces just the fixed reader. It keeps the same fallback for stored, dynamic and invalid blocks. A second equality checks the caller with the actual header word. This proves the returned plan for one block, including short inputs and boundaries. Later blocks can begin at other offsets. The source proof gives no linked buffer guarantee.

The `fullSequence` claim in `resumed_blocks.hl` carries that equality through `resume` to the whole plan returned by `framedBlock`. An empty nonfinal fixed block consumes ten bits. The next header then starts two bits into the next octet. Run `hale run --lean-derive tests/lean/verification/resumed_blocks.hl` to see how the example checks a literal in that second block, a reserved header and zero available space. The readers optimize the first block and share the existing loop over the exact remaining suffix. The equality holds for all finite inputs. The runtime assertions about the output buffer cover only the examples.

The `dynamic_header.hl` example reads a dynamic block at an octet boundary. Run `hale verify tests/lean/verification/dynamic_header.hl --lean-derive --lean target/dynamic --check-lean target/dynamic`. The `countHeader` claim compares a three-octet reader with the bit-at-a-time `header` for every input and distance-code limit. The proof checks all shorter endings and a third octet with an arbitrary tail. A wrong block type already fails on the first byte. On the dynamic path, the seventeenth bit completes the code-length count. The remaining seven bits start the next field.

Both readers call `enter`. Look for `inspect_` in `Proofs.lean` to see the comparisons of the actual suffix, counts and limit passed to that function. The `standardPlan` and `strictPlan` claims instantiate the limits 32 and 30. The `bounded` claim compares the fused output with `dynScalar` for every capacity, including partial output and error status. These are source proofs. The dictionary reader is shared, and a linked implementation still needs evidence for its loads, shifts and output writes.

The next example reads two three-bit code lengths directly from the third octet. Run `hale verify tests/lean/verification/packed_lengths.hl --lean-derive --lean target/lengths --check-lean target/lengths`. The `widths` claim compares `bulk` with the original `single` reader for every three input words, suffix and limit. Six steps in `Proofs.lean` account for the six bits that `bulk` handles together. The seventh bit still belongs to the next length.

The field that controls the number of lengths has four bits. Adding four gives at least four lengths, so the scalar reader cannot finish while reading the first two. Lean checks that fact from the shifts and masks in `fields`. The `checked` claim then compares the complete output with `dynScalar` for every finite input and capacity. The readers share the rest of the dictionary computation.

In `unaligned_widths.hl`, compare `fromCounts` with `enter`. One calls `direct` and the other calls `outer` with two zero registers. The compiler can reuse the comparison with `scalar`, which initializes exactly those registers. Look for `Reader_` in `Proofs.lean` to see which equation was applied. The count check, earlier widths and bit suffix still have to agree. This also works when the grouped reader changes how it looks up symbols and needs a separate proof for that change.

In `mixed_blocks.hl`, the dynamic branch reads the counts at bit three and passes the final flag to `endBody`. The other branch uses the fixed reader above or the original stored and reserved paths. The `branches` claim compares the two dispatchers for every supplied header word. Its proof checks the guard and both arms. The compiler can use a previously proved equality inside one argument of a call only when the other arguments match.

The `first` claim supplies the input’s own header word. The `sequence` claim then compares the complete returned plan with `framedBlock`, including the next block on an unaligned suffix. Run `hale run --lean-derive tests/lean/verification/mixed_blocks.hl` to exercise all four block types. The example checks a partial copy at runtime. A universal statement about output writes or the linked decoder needs separate evidence.

Run `hale verify tests/lean/verification/mixed_decoder.hl --lean-derive --lean target/decoded --check-lean target/decoded` to follow that plan through the checksum and output limit. In `deliveryResult`, the result of `whole(compressed(p))` replaces the ordinary plan inside `checkedWindowed`. The room, window, trailer and outer `deliver(p, …)` must all stay the same. The compiler proves the producer comparison independently and replays it at the caller's arguments. In `Proofs.lean`, look for `congrArg` around those two calls.

The `frameResult` claim compares all returned bytes and the final status with `frameSpec` for every frame and capacity. For example, the damaged frame in `main` has two payload bytes. With room for one it returns the first byte and reports `Full`. With room for two it returns both and reports `Checksum`. The length bound and byte range are separate theorems. The model's publication theorem assumes a destination that fits. It leaves physical stores to the backend.

To check the output before clipping, find the `outcomes` claim in `sliding_window.hl`. Even a bad checksum can follow a long prefix. With `--lean-derive`, `c_15_word_fit` proves that each emitted word fits in a byte for every envelope, including that prefix. The proof follows the literal or history lookup through checksum inspection. Look for `word_fit` under `structural_projections` in the manifest. Terminal codes retain their own fields. A caller still needs a separate length bound and a writable destination.

The companion theorem `c_15_traversal_bound` counts output cells before clipping. For `Body(body, w, window)`, the upper bound is the number of actions in `framedBlock(body)`. Both expansion and inspection emit at most one cell per step and continue on the current input's tail or stop. The other envelope variants produce zero cells. Look for `traversal_bound` in the same projection. Its optional `prepared` entry identifies the constructor, field and function used to compute the measured sequence. Without it, the bound counts the first argument directly. The theorem covers the reference and every member execution. A compressed byte can describe many actions, so a caller still needs a separate proof that the output fits its writable destination.

The fixed-code reader in `fixed_lookahead.hl` emits `((x & 511) >> 1) - 48` on a branch where `(x & 511) >= 96`. The mask caps the shifted value at 255. The guard puts it at or above 48, so subtraction cannot wrap. In a caller’s `word_fit` proof, look for `offsetExact` to see Lean check both ends of the range. A lower threshold of 95 would allow 47 before subtraction. In that case the compiler can still prove a length bound independently of byte fit.

Some parsers return a sequence inside a tagged result. In `header.hl`, a successful `Body(xs, w, window)` needs at least one flag byte plus four trailer bytes in addition to `xs`. The theorem `c_N_payload_size` gives `length(xs) + 5 ≤ length(input)` even when `xs` is empty. A caller that already supplied the first byte can enter at the flag. The theorem holds for arbitrary input registers. Errors and incomplete results have no payload. The original refinement still distinguishes their exact tags.

With `--lean-derive`, `payload_size` records the zero-based tag and field of the returned sequence. The compiler checks every shorter input shape and proves the growth bound on each fold step.

A length bound alone would allow two readers to share a splitter that adds one to every word. In `header.hl`, look for `payload_size.slice` and `c_N_payload_slice`. When the result is `Body`, the returned words are an unchanged, contiguous part of the input ending exactly four words before the end. At least one word precedes them. The proof checks the whole 64-bit value of each word, even if it lies outside the byte range.

To check the trailer itself, run `hale verify tests/lean/verification/trailer_reader.hl --lean-derive --lean proof --check-lean proof`. The `layout` claim compares the imported splitter with a calculation using powers of 256. For example, after one word the saved value fits in eight bits. The next shifted octet occupies different bits, so adding it and taking the bitwise union agree. Hale discovers this fact for each partial result, then proves that any number of earlier words leave the trailer intact. In `grade_pair.hl`, the same reasoning works with three and five bits and a running count.

The `header` claim reuses the trailer proof. It compares the computed window size with an eight-entry table and the header sum with a shift and bitwise union. Both readers use signed remainder by 31. Try changing `cmf << 8` to `(cmf & 255) << 8` in a copy of the reference. The header claim fails for a negative carry, but the trailer proof still holds. A decoder that starts with zero and masks every reset can still prove agreement at its own entry. Its proof uses the initial value and checks every recursive call.

To check what happens when a trailer disagrees with the data, run `hale verify tests/lean/verification/inspection.hl --lean-derive --lean proof --check-lean proof`. The `account` claim gives each byte a weight equal to the number of bytes from there to the end. The `statusLaw` claim keeps every output word and checks the checksum only on success. For example, an invalid copy distance after a long prefix must still report `Distance`, even with an incorrect trailer.

The two checksum calculations also assemble the final word differently. The imported `digest` keeps the low 32 bits of the result. The reference `halves` keeps 16 bits of each input before shifting. Hale checks that the same bits arrive in the same positions for every pair of words.

The `inspected` claim uses both equations inside the `Body` case. Try changing the weight from `1 + lengthResidue(t)` to `2 + lengthResidue(t)`, or shifting the high half by 15 in `halves`. The status rule survives. The checksum and the envelope comparison lose their proofs. The two paths still use the same block parser and expansion.

To check the bit order used to read each block, run `hale verify tests/lean/verification/bit_order.hl --lean-derive --lean proof --check-lean proof`. The reader shifts and then masks. The reference masks each position first. For example, `(x & 128) >> 7` always gives a single bit. Shifting it by six instead can give two and breaks the comparison.

The decoder regression combines this check with the independent block continuation in `block_sequence.hl`. It compares the complete results of both decoders, including the prefix before an error. The two paths still use the same parser for each individual block. If unrelated claims fill the initial 32 slots, Hale can retry an open comparison with equations relevant to its inputs and functions. Both selections use the same limit.

The two-writer regression in `structural/compression_m3.rs` asks whether you can replace `compress(xs)` with `writeFrame(xs)` inside either decoder. The second writer adds the checksum as it finishes packing the last byte. Hale first proves that both writers return the complete frame specified in `checksum.hl`, including the header, any partial byte and all four trailer bytes. This equality lets Lean substitute the writer before the decoder uses its input. The `receive` claim checks the returned bytes and status at the original capacity. Adding one to the capacity in just one call breaks `receive` even though the writers still agree.

The `arbitraryTrailer` regression lets the caller supply any four trailer bytes. With payload `[255]`, the checksum is 16777472. Change it to 16777473 and give either reader one byte of room. It returns the byte and reports `Checksum`. With zero room it reports `Full` before it can return the byte. The proof compares the entire result for all inputs and capacities, including the case where the last byte uses the last slot.

Run `hale verify tests/lean/verification/supplied_runs.hl --lean-derive --lean target/receipts --check-lean target/receipts` to check an overlapping copy with an arbitrary trailer. In the example, flipping one trailer bit gives `ABABAB` followed by `Checksum` with six bytes of room. With five bytes it gives `ABABA` followed by `Full`. The `receipt` claim covers every finite input, trailer word and room word. It compares the reader directly with `expected` on the original input. The compiler proves the reader equation at the actual batches, then uses the coalescer’s losslessness inside the result. Changing only the supplied trailer at that call leaves the three batch comparisons intact.

In `unaligned_receipt.hl`, `checked` replaces the reader in `fast` while keeping the frame and output capacity. How can `stages` compare the two without a separate claim relating those readers? Each reader agrees with `baseline` on every frame and capacity. Hale proves both full equations and uses them at the same call arguments. The `receipt` claim goes further and compares the result with `expected` on the original input. Agreement on the byte count alone would leave that comparison open.

How much of the *encoded* frame fits? Run `hale run --lean-derive tests/lean/verification/bounded_writer.hl`. With one slot, `send` writes the first header byte, 120, and reports `Full`. An empty payload still needs eight bytes for the frame. With seven slots, the last checksum byte is missing. With eight, the writer reports `End`.

The `agreement` claim compares `send` with `asFrame` on every input and capacity. The reference builds the frame bit by bit and limits the result. The writer checks capacity before each header or payload octet and limits the final bytes and trailer. A symbol can straddle the boundary. The first octet must survive even if the second cannot fit. Run `hale verify tests/lean/verification/bounded_writer.hl --lean-derive --lean target/writer --check-lean target/writer` to replay the comparisons.

What happens when the decoder has room but the encoder runs out first? Run `hale run --lean-derive tests/lean/verification/bounded_transfer.hl`. For the single input word 321, the encoded frame needs nine octets. Eight slots leave the last checksum byte unwritten. The caller returns `Full` and no decoded bytes. Nine slots and one byte of output room give 65, the low octet of 321, followed by `End`. A complete frame with too little output room returns the decoded prefix followed by `Full`.

The `outcome` claim compares `stream(xs, space, n)` with `ideal` for every input and both capacities. The specification checks whether the complete encoded frame fits in `space`. On success it limits the original low octets to `n`. In `MANIFEST.json`, the output bound for this claim names argument 2, counting from zero. Argument 1 controls the encoder. The two capacities can differ.

To check the other reader, run `hale run --lean-derive tests/lean/verification/bounded_codec.hl`. The `complete` claim compares what both readers do with a published frame, even when its bytes are malformed. For instance, an empty frame gives `Short`. If the writer failed to finish the frame, the caller returns `Full` without invoking the reader. The `outcome` claim checks the complete path from `sendAndRead` to the same `ideal` specification, including both capacities.

Look for `complete` in the same package. Its output bound uses argument 1 of `decode(xs, n)`. The proof checks `Completion::Short` returns no bytes and `Completion::Written(bytes)` passes the quota to the decoder. For `sendAndRead(xs, space, n)` the bound follows `n` to argument 2. Reading a quota from a field of the published value would leave this caller bound open.

In `bounded_trailer.hl`, the sender supplies the checksum. Run `hale run --lean-derive tests/lean/verification/bounded_trailer.hl` to see when an incorrect checksum becomes observable. With two slots for the frame the caller returns `Full` with no decoded bytes. If the frame fits but only five of six decoded bytes fit, the caller returns those five followed by `Full`. With room for all six, it returns all six followed by `Checksum`. The `outcome` claim compares the whole result for every finite input and every trailer word. Argument 2 controls publication and argument 3 bounds the decoded output, counting from zero.

Can a copy use a byte from an earlier block? Run `hale run --lean-derive tests/lean/verification/interleaved_stream.hl`. Each input word requests four copies of its low byte. A stored block supplies the first. A fixed block reads the newest byte three times, so the second and third reads use bytes the copy just wrote. The next header starts at bit 22 of that fixed block and crosses an octet boundary.

For the inputs `-1` and `257`, seven slots give four bytes of 255 and three of 1 followed by `Full`. Eight slots give the last 1 and `End`. The `output` claim compares the exact prefix and status for every finite sequence and capacity. In `interleaved_runs.hl`, `sequence` checks the commands and the unread suffix at each block boundary. Moving the final flag by one bit breaks that proof even if both readers still agree.

Run `hale run --lean-derive tests/lean/verification/grouped_blocks.hl` to start with ordinary input words. The writer switches to a copy when it groups four equal words. In this example, one input group takes three block reads. The `output` claim compares both readers with `observed` on the original input, including when space runs out during the copy.

In `dynamic_runs.hl`, the final copy uses a dynamic dictionary. The `sequence` claim checks the parsed commands. The `outcome` claim compares both readers with the expected bytes and status for every capacity. Try changing the final octet from 25 to 17. That removes the distance code needed by the copy. The readers still agree with each other, but Hale can no longer prove the intended output. In `meter_page.hl` the same proof step checks two sums over a 128-word calibration page with different starting offsets.

What if another block follows the copy? Run `hale run --lean-derive tests/lean/verification/dynamic_groups.hl`. The example starts with 1, four copies of 321 and a final −1. Four slots hold 1 and three copies of 65, followed by `Full`. Six slots hold the complete sequence, including the last byte, 255. The `output` claim checks the bytes and status for every input and capacity.

Run `hale run --lean-derive tests/lean/verification/groups_stream.hl` to compare the unaligned and single-pass readers on the same writer. In `receive`, try passing `n + 1` to `unaligned`. The extra slot changes where the reader stops. Hale leaves `output`, `online` and `batch` open. The independent `singlePass` and `everyFrame` claims still hold.

Run `hale run --lean-derive tests/lean/verification/supplied_trailer.hl` to compare two ways to encode and read the same input with a caller-supplied checksum. Flip one checksum bit. With six slots, the reader delivers all six bytes and reports `Checksum`. With four slots, it delivers the first four and reports `Full`. The `agreement` claim compares every byte and the final status for any supplied word and capacity.

In `trailer_stream.hl`, try giving only `direct` an extra output slot. The unaligned reader can now deliver an extra byte. Both `directResult` and `directAgreement` stay open. The single-pass reader still has its original capacity, and its two claims still hold.

Run `hale run --lean-derive tests/lean/verification/published_groups.hl` with four copies of 65. The fixed writer needs 25 bytes and the dynamic writer needs 35. Give each writer 25 bytes and each reader three output slots. Both paths return `Full`. The fixed path delivers three copies of 65 before running out of room. The dynamic writer cannot publish its frame, so its reader delivers nothing. In `dynamicResult`, try checking the size of `compact(xs, w)` instead of `dictionary(xs, w)`. Only `dynamicCapacity` stays open.

In `meter_stream.hl`, each raw sample comes with a calibration page and a copy of the sample. The reader must find the marker at the end of the page and return the rest of the input intact. The example sends −5 and 9. It expects −5, 119, 9 and 133 in that order. Changing `Mark::Offset(sum, t)` to `Mark::Offset(sum, tail(t))` loses a sample. The `corrected` claim stays open and the imported page comparison still holds.

On `zlib.hl` the `envelope` and `carried` references return the original sequence itself, so `preserves_input` records the stronger field equality. These are source results. They give no physical layout or linked-entry guarantee.

For `padding` in `zlib.hl`, the compiler follows the bit position from the initial call and proves the number of fill bits at every reachable position. The projection records `round_to: 8`. Packing and unpacking `n` bits returns exactly `((n + 7) / 8) * 8` bits using natural-number division. Empty input stays empty and a whole octet needs no fill. The same induction finds a group size of three for the five-bit readings in `triples.hl`. The length theorem accompanies the existing content proof, which still checks the value of every fill bit.

With `--lean-derive`, `length_stream.hl` proves that at most `n / 4` lengths can be returned from `n` input cells, including any complete prefix before truncation or a corrupt complement. The reader must consume four cells before the first result and after every restart. `roster.hl` uses the same reasoning for three-person teams. Look for `reader_bound` in the structural projection and, when the initialized reader survives, in its Wasm binding. A decoded length can be 65535. The bound counts elements. Writing one byte per result still requires each value to fit and a valid destination.

In `split_headers.hl`, the encoder writes two length bytes and their complements. Two `composed-recursive-image` bindings check `recovered` and `consistent` after encoding. The `recursive-image` proof of `malformed` checks every aligned four-field input. Its mask marks bits where LEN and NLEN agree. For high bytes 0 and 254, that includes 256. Substituting OR for XOR can preserve this example and both round trips, but fails for overlapping set bits. The same reasoning checks a full-width change mask and a duplicated byte in `sensor_channels.hl`. These proofs assume aligned fields and leave raw bitstream parsing open.

For `expansion` in `zlib.hl`, the retained `stream` worker starts with empty history and the supplied room and window. A successful copy reads the same distance three times with `at` on the old history. The next step must receive the history with that byte prepended by `put`. The proof checks the distance limit, missing history and full output. Capacity counts emitted cells and leaves the size of the old history unrestricted. The closed command rejecting a header is separate evidence.

For a retained Wasm header caller, look under `continuation.execution.source_bytes` in the manifest. In `Artifact.lean`, `_prefix1_bytes` takes the two header words, four trailer words, first payload word, remaining payload and room. The header must pass the method, window, divisibility and dictionary checks. For the reserved block type, the first payload word must satisfy `(a & 6) == 6`. For the final fixed end symbol, `_prefix2_bytes` takes a second payload word and requires `(a & 255) == 3` and `(b & 3) == 0`. The other six bits of the second byte remain in the tape. The caller proof preserves failures, including a bad checksum. Neither path requires a matching trailer. The separate `_prefix0_excluded` proof rules out exactly two cells because every nonempty payload produces at least eight. Other parser paths and physical input and output access remain open.

In `archive_flags.hl` the same direct update stores the low bit of each of 16 channels. The proof checks the packed word, the entire copied archive and each echo. Neither worker needs a trim pass or checksum helper. Each call path needs evidence for its own update.

A worker can mix inlined updates and helper calls. For `unboundedReplay` in `ring_telemetry.hl`, when `Record` inlines the update, the proof checks the stored byte, its link to the old history and the copy passed to recursion. An `Echo` that calls the helper after a lookup uses the execution theorem for that call. Changing the byte mask can leave the sample digest unchanged while breaking the universal proof.

In `stored.hl`, `roundtrip` and `delivered` use the retained `encode` entry. Look under `prior.frame` for `blocks`, the `trailer` helper and the initial words `[1, 0, 0]`. The `ProcessWrapped` proof passes the entire encoded result to the initialized reader. It assumes that the caller supplies that same live, immutable image to the second entry. For `detects`, the prefix is inside `corrupt`. A `Pipes` proof follows both calls, starting with `[1, 0, 1]` and ending with two copies of the decoded output. Both proofs keep the flag fixed only while the recursive calls preserve it. In `settled_journal.hl`, the same method checks the opening balance, entry count, fee and every receipt field. Swapping the closing balance and count can leave the printed total unchanged.

For `bounded` in `stored.hl`, the reference reads the whole input and applies `limit` to the result. When both workers survive, look for `reader_comparison` in the binding. Its theorem checks `scan` and `stream` on the same input. A checksum error after the last permitted byte remains visible. A further payload byte instead reports a full destination. The comparison uses the declared observer for both outcomes. It checks the retained workers even if the command never exercises that input. The same rule applies to fixed prefixes in `literal_run.hl` and incomplete instrument records in `paired_readings.hl`.

To check the encoder independently, compare `encode` with a function that constructs the expected bytes without calling the encoder or its checksum helpers. The `stored_writer_matches_the_entire_independent_wire_image` test does this on the same module. Its `complete` claim covers the two header bytes, each one-byte block, the empty final block and all four checksum bytes. In `Proofs.lean`, `congrArg` restores the two header cells around an induction over the remaining output. In the manifest, look for `wrapped-recursive-image` and the worker and trailer under `frame`. This checks one specified encoding. Other valid block layouts can produce different bytes for the same input.

For this encoding, `writer_size` gives the exact room needed for the result. Count six bytes per input cell, two bytes for the header, five for the final block and four for the checksum. Look for `c_0_size` in `Proofs.lean`. It proves the formula for every finite input and proves that each word fits one byte. The journal archive uses one cell per entry plus seven cells. Its unrestricted balances can exceed 255, so its byte adapter requires a separate range check. Both adapters require a destination that fits in the address space.

```sh
# Check linked native and Wasm artifacts end to end
src=tests/lean/verification/ordinary.hl
hale build "$src" --target-cpu portable -o target/pricing
hale verify "$src" --lean target/native.lean --lean-derive --lean-artifact target/pricing --check-lean target/native.lean

hale build "$src" --target wasm32 -o target/pricing.wasm
hale verify "$src" --target wasm32 --lean target/wasm.lean --lean-derive --lean-artifact target/pricing.wasm --check-lean target/wasm.lean
```

---

<a id="auditing-proof-dependencies"></a>

## 4. Auditing proof dependencies and Independent Replay

### Package Dependency Audits (`hale ingest-lean --package`)

Turn every compiled theorem root in a generated package into a sealed Hale architecture graph and verify its trust laws:

```sh
hale verify tests/lean/verification/ordinary.hl --lean target/pkg --lean-derive --check-lean target/pkg
hale ingest-lean --fold-imports --package target/pkg -o target/audit
hale verify target/audit/main.hl --lean target/graph --lean-derive --check-lean target/graph
```

- **Verified trust policies:** `no_sorry`, `no_custom_axiom`, `no_native_decide`, `no_unsafe`, `no_hole`, `theories_are_sealed`, `horizon_is_quarantined`, and per-layer `layer_<i>_no_upward` (separating `proof_uses` from `type_uses`, so an extra axiom hidden inside a proof of `True` fails `no_custom_axiom`).
- **What `target/audit/coverage.json` checks and reports:**
  - Validates artifact file size/SHA-256 when `--artifact <bin>` is supplied, rejects missing/swapped member bindings or forged `derivation_checked` / `word_fit` entries, and checks quantified scalar `ensures` / `theorem` claims against each linked member's decoded return value.
  - Reports `package.claims`, `model_theorems`, `linked_claims`, `open_ordinals` (claims without a model theorem), `model_only_ordinals` (model theorems without target bindings), `claim_rows`, `call_sites` (`enclosing_theorem`), `receivers`, `idempotency`, `method_projections`, and `sequence_bound.byte_output` / `word_fit`.
- **Structural and linked-reference checks:** a native caller's imported theorems and definitions must state exactly what the audit restates, compared as unreduced expressions, so a weaker statement that would still evaluate to the same Boolean is refused with `exact statement mismatch` or `exact definition mismatch`. That Lean run is capped at `HALE_INGEST_LEAN_MAX_MEMORY_MB` MiB (default `8192`). A run that reaches the cap, or any other resource limit, is reported as a resource failure (`not a refusal`), never as a refusal, and the audit fails either way.

### Corpus Sweep and Dual Independent Kernel Replay (`leanchecker` & `lean4lean`)

Export compiled kernel proof bodies (`proofs.jsonl`) and replay them through two independent checkers without running Hale:

```sh
# Inside any built Lean package directory (`target/pkg`):
lake env leanexport Main -- c_0 c_1 > target/proofs.jsonl
lake env leanchecker --from-export target/proofs.jsonl
lake env lean4lean --import target/proofs.jsonl

# Sweep all tests/lean/verification/*.hl fixtures (add --linked and/or --replay-terms):
python3 scripts/verification-coverage.py --hale target/release/hale --linked --replay-terms target/coverage-results
```

### Replaying Standalone Runtime and Allocator Models

```sh
# 1. Pure Lean runtime session, arena, and reader models (replayable with `lean` alone)
scripts/check-runtime-models.sh target/runtime-replay

# 2. Wasm32 allocator wrapper flag/forwarding check (replayable via `lean Artifact.lean`)
target/release/hale build tests/lean/verification/linear.hl --target wasm32 -o target/linear.wasm
scripts/check-wasm-allocator.sh target/linear.wasm target/wasm-allocation

# 3. Native (x86-64 / ARM64) arena fast-path reservation and shared-mutex lock/unlock wrappers
target/release/hale build tests/lean/verification/ordinary.hl --target-cpu portable -o target/app
cargo run --release -p hale-cli --example check_reservation -- target/app target/reservation
cargo run --release -p hale-cli --example check_allocator_lock -- target/app target/lock
```

---

<a id="translating-arithmetic-and-claims-from-lean"></a>

## 5. Translating arithmetic and claims from Lean

You can also start from an existing, trusted built Lake project and import supported Lean 4 definitions, theorems, or declaration graphs into Hale:

```sh
# 1. Translate executable Int64 definitions and universally quantified theorems into Hale + claims
hale ingest-lean --translate --module Init Int64.add Int64.le_trans Nat.add_comm -o target/words
hale ingest-lean --check-translation target/words --module Init Int64.add Int64.le_trans Nat.add_comm
hale verify target/words/main.hl --lean target/word-proofs --lean-derive --check-lean target/word-proofs

# 2. Extract arbitrary Lean kernel terms as typed Hale occurrence graphs (add --prove for Nat/Fin index search)
hale ingest-lean --kernel --prove --module Init Nat.le_refl Nat.add_assoc Nat.mul_add -o target/indices
hale ingest-lean --check-kernel target/indices --prove --module Init Nat.le_refl Nat.add_assoc Nat.mul_add
hale ingest-lean --survey-kernel target/indices/expressions.jsonl -o target/survey.jsonl

# 3. Plan & kernel-check structural dependent equality/connective proofs (200k heartbeats, 2048 recursion depth)
hale ingest-lean --plan-structural inputs/chunk-*.jsonl -o target/plans.jsonl
python3 "$HALE/scripts/check-lean-structure.py" --module Main \
  --plans target/plans.jsonl --inventory inputs/inventory.json --out target/checked

# 4. Audit single theorems, declaration cones, and unfolded architecture towers
hale ingest-lean --module Example Example.headline -o target/seed
python3 "$HALE/scripts/lean-cone-coverage.py" target/seed target/batches --src src --output target/cone.json
hale ingest-lean --verify-architecture app My.theorem -o target/certificate
hale ingest-lean --check-architecture target/certificate app My.theorem
python3 scripts/check-lean-tower.py app My.theorem target/certificate
```

- `--translate` maps 64-bit `Int64` operations and theorems to Hale functions and `claims` (`Nat.add_comm` is recorded in `expressions.jsonl` as unsupported for wrapping words, while `Int64.le_trans` receives a fresh Hale proof recorded under `independent_proof` in `coverage.json`; measure `Init/Data/SInt` coverage with `scripts/lean-translation-coverage.py`).
- `--kernel [--prove]` preserves de Bruijn occurrence graphs (`ExprId`, `ContextId`, `UseId`) in `main.hl` and emits standalone `HaleKernelProofs.lean` + `correspondence.json` without reading the source theorem's proof (`scripts/extract-lean-kernel.py`, `scripts/lean-kernel-coverage.py`).
- `--module` and `--verify-architecture` audit arbitrary Lean theorem dependency cones (`narrow_waists`, `ranked_first_blockers`) and emit source-only architecture certificates without executing untrusted source code from a dump.
