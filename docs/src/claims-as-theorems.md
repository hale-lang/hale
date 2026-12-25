# Claims as Theorems — the Generated Lean Package

`hale verify` judges every claim in a program over one model of it (the
[Application Model](./the-model.md)). Since decision F.69 it can also
write that judgment out as a **Lean 4 package**: the model as a
definition, every certified claim as a theorem, and every theorem proved
from a certificate the compiler emits and a verified checker re-checks.
A Lean kernel then confirms what `hale verify` reported, independently of
the compiler that reported it.

Write the program and its claims in Hale. The compiler generates the
Lean package and proof terms. You can supply a linked Wasm module or
a native ARM64 or x86-64 executable to check a particular function.
Regenerate the directory whenever you change the inputs.

## Three verbs

```sh
hale verify shop.hl --lean shop.lean          # write the package
hale verify shop.hl --lean-check shop.lean    # is shop.lean a fresh emission?
hale verify shop.hl --check-lean shop.lean    # lake build, every theorem
```

`--lean <dir>` writes the package (and overwrites one). `--lean-check
<dir>` regenerates it in memory and refuses a directory that differs by a
byte, or that holds a file the emission does not write — the same
contract as `hale fmt --check`, so a committed package is kept current by
CI. `--check-lean <dir>` first checks that the package was emitted from the
program it is given (its `shape_hash`, `law_digest` and `inputs_digest`
are the program's now — a package of another program, or of this one
before its claims changed, proves nothing about it), refuses any file
whose digest is not the one `MANIFEST.json` states, then runs `lake
build` under the pinned toolchain and reports each refused theorem **at
the claim's line in the Hale source**. A theorem Lean ran out of budget
on (a recursion or heartbeat limit) is reported separately: nothing was
refused and nothing was proved.

Both `--lean` and `--lean-check` need a program that typechecks; a
program with a violated claim still gets a package, in which that claim
is not a theorem but a `not_emitted` row with its verdict. `--check-lean`
needs `lake` (install the toolchain named in `lean-toolchain` with
`elan`); it says so and exits 2 when it is missing.

## What the package contains

```text
shop.lean/
  lean-toolchain      the pinned Lean release
  lakefile.toml       two libraries: HaleCore and the program's
  HaleCore.lean, HaleCore/*.lean
                      the trusted base, copied from the compiler
  Model.lean          def model : Model := { … }   the program's rows
  Claims.lean         def claim_<n> : Claim := …    one per certified law row
  Certs.lean          def cert_<n> : Cert := …      the compiler's certificate
  Proofs.lean         theorem c_<n> : claim_<n>.holds model :=
                        check_sound claim_<n> model cert_<n> (by decide +kernel)
                      and, when a group is declared `base except { … }`,
                      theorem groups_defined : groupDefsOk model = true
  Main.lean           what `lake build` builds
  MANIFEST.json       identities, the theorem ↔ claim map, a digest per file
```

Every number in `Model.lean` is a row index of the canonical model (a
function is its `functions` index, a locus its `loci` index, and so on);
the display spelling beside it is a comment. `MANIFEST.json` carries the
model's `shape_hash`, the `law_digest` and `inputs_digest` of the
topology artifact, the digest of HaleCore (`core_version`), the
`ANALYSIS_SEMANTICS_VERSION` the denotation was written for, and for
each theorem the law row's ordinal, name, and source span.

## Reading a claim in Lean

After building the package for `tests/lean/verification/contracts.hl`,
open `Main.lean` or check the claim from another module.

```lean
import Main
#check HaleClaims.Demo.bounds
#print HaleFunctions.larger
```

The theorem quantifies over `x` and `y`. Both comparisons use the
signed value of `HaleFunctions.larger x y`. The transparent definition
shows the projected branch over `BitVec 64` words. The theorem uses
`c_2` directly, so Lean checks that the readable type means the same
thing as the proof’s type.

In the package for `tests/lean/regressions/wasm-runtime-keys.hl`,
`#check HaleClaims.Demo.once` shows `HaleHistory.Keyed.Checked`
applied to `HaleSessionRules.Requests.Replies.id.session`. Print that
rule to see the direct key projection. The checked predicate includes
the behavior of other keys and the conditions for recovery. The topic
names describe the source of that projection. Checking the linked
handler and establishing the storage assumptions are separate steps.

Where a public type cannot faithfully use source names, its declaration
keeps the ordinal’s exact type. The doc comment still shows the claim.

## Translating arithmetic and claims from Lean

Run the following commands inside a trusted Lake project with its modules
already built. The example uses Lean's own library. Choose a new directory.

```sh
hale ingest-lean --translate --module Init Int64.add Int64.le_trans Nat.add_comm -o words
hale ingest-lean --check-translation words --module Init Int64.add Int64.le_trans Nat.add_comm
hale verify words/main.hl --lean proofs --lean-derive --check-lean proofs
```

Open `words/coverage.json`. Look up `Int64.add` to find the exported
function's symbol. Its parameters and result carry the same 64 bits as
Lean. `Int64.le_trans` becomes a universally quantified claim with both
hypotheses intact. `Nat.add_comm` stays in `expressions.jsonl` with an
unsupported status in the report. A wrapping machine word cannot represent
every natural number.

Find each translated row's `locus` and `method` in the same report.
The method forwards its arguments to the public export or evaluates
one instance of the predicate. The owning constitution states the
quantified claim. Evaluating one instance cannot establish it for all
inputs.

The first command checks correspondence with the compiled module and
records the ordinary verifier's separate `independent_proof` verdict
for each translated claim. The second repeats extraction and compares
the generated files. Regenerate older directories before comparing
across compiler versions. The third checks the emitted proof package.
A claim can pass correspondence and remain `uncertified`. Read the
producer's `diagnostic`, when present, to distinguish unsupported
reasoning from an exhausted budget. A `violated` verdict indicates a
counterexample. An unsupported translation instead has a `failure_stage`
and no claim. Audit dependencies separately to inspect the source proof.

For the coverage denominator, run
`python3 ../../scripts/lean-translation-coverage.py --hale ../../target/release/hale`
from `lean/HaleCore` after a release build. The script selects explicitly
named `Int64` definitions and theorems in the installed toolchain's
`Init/Data/SInt` sources and checks the returned inventory against the
selection. It reports translation, independently of proof search.

### Representing Lean expressions as Hale data

To inspect a theorem even when there is no executable representation,
run the following from a trusted, built Lake checkout.

```sh
hale ingest-lean --kernel --module Init Fin.ext List.rotateLeft Nat.rec -o terms
hale ingest-lean --check-kernel terms --module Init Fin.ext List.rotateLeft Nat.rec
hale verify terms/main.hl
```

Read each method in `terms/main.hl` as a finite graph. Its record
contains the declaration type, any transparent definition value and
recursor rules. `ExprId` identifies shared syntax. `ContextId` follows
lexical scope. `UseId` identifies one expression in one context.
For example, the same de Bruijn index zero can name an argument or a
proof in different contexts. An application's children keep the
function and argument in that order, including implicit arguments.
Its inferred type includes the substitution of the argument into
the result type.

`terms/coverage.json` maps each declaration to its record and owning
theory. An external reference names a declaration outside the selection.
Request it as a root to inspect it too. If Lean cannot annotate a term,
the raw graph remains available with a `kernel_error` and status
`syntax`. Replay regenerates the source and compares all four files.
The verification command checks the structural claims. It cannot
establish any of the propositions represented by those records.

### Checking independent index proofs

Pass `--prove` when you want to try the compiler's exact index
verifier on the returned data. Run the following inside a trusted
Lake project with a compatible Lean toolchain.

```sh
hale ingest-lean --kernel --prove --module Init Nat.le_refl Nat.add_assoc Nat.mul_add -o indices
hale ingest-lean --check-kernel indices --prove --module Init Nat.le_refl Nat.add_assoc Nat.mul_add
```

Inspect `coverage.json` for three different results. The graph can
be typed even if projection fails. The verifier can leave a projected
statement uncertified. A successful proof also needs a kernel check
that the generated proposition matches the original. For example,
`Nat.mul_add` needs nonlinear multiplication. Its graph survives, but
this projection cannot submit that theorem to the linear fragment.

`HaleKernelProofs.lean` contains the compiler's candidates with
positional names. It imports only Lean. Its compilation excludes
the source project. `correspondence.json` identifies the original
statement checked against each candidate and lists the axioms used.
The source theorem's proof is never an input to discovery.

When the elaborator cannot confirm an application domain, ingestion
asks Lean's kernel to check definitional equality in the same scope.
A successful check preserves the typed application. Proof discovery
still has its own eligibility requirements.

### Surveying larger selections

Run `hale ingest-lean --survey-kernel indices/expressions.jsonl -o survey.jsonl`
for a per-root inventory of the records in the example above. This reads
one declaration at a time. It reassembles parsed Hale records before
asking the shared verifier for candidates. An annotation error preserves
the syntax. A projection refusal records where translation stopped.
A first refusal count is an upper bound on how many statements one
change might unlock. More restrictions can follow it.

Survey rows always say `"correspondence":"unchecked"`. Re-extract the
projected names using `--kernel --prove` in the trusted project, match
the individual input line digests, and replay with `--check-kernel`.
Only then count successful verdicts.

For a complete benchmark, begin in a trusted compiled project, set
`HALE` to a Hale checkout with a release build and use the unfolded
audit dump. The extraction script selects local modules by paths under
`--source` and follows both statement and proof edges through imports.
It compiles the same extractor with the project's toolchain. Both
output directories must be new.

```sh
python3 "$HALE/scripts/extract-lean-kernel.py" --module Main --root My.theorem \
  --dump app/declarations.jsonl --source src --out inputs
python3 "$HALE/scripts/lean-kernel-coverage.py" --hale "$HALE/target/release/hale" \
  --module Main --inventory inputs/inventory.json --chunks inputs --out results
```

The benchmark checks one result per selected name, reports every
first refusal, and re-extracts and replays all projected theorems.
`results/declarations.jsonl` records each row. `results/coverage.json`
keeps every selected theorem in the denominator. Private names and
helper spellings remain in the count. These scripts require Python
3.10 or newer and a project with Lean's native compiler available.

### Structural proof plans

A dependent statement can support an independent proof even when it
has no executable or arithmetic projection. In a trusted compiled
project, run these commands with the Hale checkout in `HALE` and a
release build on PATH. The inventory is the one emitted by
`extract-lean-kernel.py`. For a single `--kernel` package use its
`expressions.jsonl` file and omit the first `--inventory` argument.

```sh
hale ingest-lean --plan-structural inputs/chunk-*.jsonl -o plans.jsonl
python3 "$HALE/scripts/check-lean-structure.py" --module Main \
  --plans plans.jsonl --inventory inputs/inventory.json --out checked
python3 "$HALE/scripts/check-lean-structure.py" --module Main \
  --plans checked/proofs.jsonl --inventory checked/proofs.json \
  --require-all --out replay
cmp checked/proofs.jsonl replay/proofs.jsonl
```

Use new output locations and the original Lean toolchain. The planner
walks the checked occurrence graph. It retains each theorem's complete
type, including abstract domains and universe parameters, and proposes
reflexivity on equality conclusions. A plan makes no proof claim.

For other goals the compiler can discharge local assumptions,
decompose propositional connectives, follow local equalities in
either direction and transport equality through a common function.
Data arguments and local definitions still occupy binder slots.
Equality paths use only the supplied hypotheses and equality
elimination. The checker rejects an invalid path even if it names
similar terms. For a conjunction it can try reflexivity on the
individual equalities. For an equivalence it can try returning each
direction's own premise. These attempts succeed only when the kernel
accepts the entire proof. A search limit or kernel timeout leaves an open goal.

The checker rebuilds each statement from the graph and compares it to
the original signature, including binder and level names. It checks
the proposed proof term in the project kernel and tests definitional
equality of its inferred type with the statement. Each attempt has a limit
of 200,000 kernel heartbeats and 2,048 recursion levels. The report
distinguishes exhaustion from a failed conversion. The checker uses the project's definitions
and declarations for conversion. It never reads the source theorem's
proof. The report lists theorem constants appearing inside statement
arguments carried into the term. Such constants remain part of the
trusted statement context.

`results.jsonl` records every statement check. `proofs.jsonl` contains
only successful instructions with their complete input statements.
`--require-all` checks this smaller file against its exact inventory.
Run the full command to audit completeness and refusal counts. Count
overlapping successes with the index projection only once by Lean name.

## Auditing proof dependencies

From the repository root, use fresh directories and a trusted build
of Hale with the pinned Lean toolchain.

```sh
hale verify tests/lean/verification/ordinary.hl --lean pkg --lean-derive --check-lean pkg
hale ingest-lean --fold-imports --package pkg -o audit
hale verify audit/main.hl --lean graph --lean-derive --check-lean graph
```

The first command checks the original model theorems. The second builds
the package and turns dependencies of its manifest roots into a Hale
program. The third checks its architecture and five trust policies.
Each sealed locus owns methods for its declarations. The entry passes
one instance of a shared dependency to each parent. `ProofLaw` checks
that calls respect the layers and paths to missing declarations go
through the horizon. A correctly isolated hole still fails `no_hole`.
A successful audit establishes the absence of known holes, admissions, extra axioms,
unsafe declarations and native reduction in the imported graph. It
cannot reconstruct a mathematical proof from dependency names.

Large dependency graphs can have hundreds of edges in one reachability
proof. For slices over 256 edges, Hale asks Lean to check membership
and closure in blocks of at most 64 edges, then prove that the blocks
cover the original lists. The execution budget still applies to the
whole claim. Check `derivation.runs_skipped` in `graph/MANIFEST.json`
for any execution reading left open.

Read `audit/coverage.json` alongside `audit/roots.txt`. Under `package`,
`open_ordinals` lists claims with no model theorem. `model_only_ordinals`
lists theorems without a target binding. Multiple bindings for one claim
count once. For a package that names a linked file, pass `--artifact FILE`
after `--package DIR` to check its size and digest.
The importer rejects an inventory that substitutes a claim for
`derivation_checked` or lists an execution as both checked and skipped.
If present, `idempotency` lists method results separately. A checked
counterexample adds a theorem root while leaving the method refuted.

For a scalar `ensures` or named `theorem` on a linked word function,
Hale checks that the entry returns a value satisfying that member's
model claim. For example, in `tests/lean/verification/ordinary.hl`,
the ABI and refinement proofs for `quote` are shared by three claims.
Neither proof alone establishes `relational`. The importer checks the
result against that claim, including the extra quantified variable
`k`. A group needs one matching result per member. Omitting the whole
group leaves it in `model_only_ordinals`.

For a single theorem in a trusted, built Lake project, try
`hale ingest-lean --module Example Example.headline -o seed` after
building `tests/lean/verification/mathematics.lean` as module `Example`.
Repeat with `Example.unsound` in a new directory. Its statement is simply
`True`, but `hale verify` on the generated program rejects the extra axiom
`Example.onlyInProof`. Look for the edge in `proof_uses`, separate from
`type_uses` in the report.

Follow `locus` and `layer` on a declaration to its owner in `loci`.
For a theorem, `hypotheses` lists proof arguments by binder position.
A `bindings` entry on the parent identifies a theorem it used to
supply one such argument to another theorem. In `Nat.le_of_succ_le`
from the pinned Lean library, `Nat.le_succ` supplies slot 3 of
`Nat.le_trans`. The latter remains independent of that particular
choice. The original argument types live in Lean, where positions
include implicit parameters. A preview can be truncated. On large
shared terms, `signature_omitted` means the display was skipped to
avoid expanding the term into a tree. Both edge lists are still read.

Both Lake modes execute project code. To work from supplied rows without
running Lean, use
`hale ingest-lean seed/declarations.jsonl Example.headline -o copy`.
This trusts the supplied dependency lists. Folding imports can add paths
by combining declarations. Use the original edges to inspect a witness.

To measure the verification fixtures, run
`python3 scripts/verification-coverage.py --hale hale results` from the
repository root with a new output directory. `results/summary.json`
counts model theorems, open claims, execution results and dependency
audits separately. `results/report.json` retains each claim's verdict.

For an independent check of the original proof terms, pass
`--replay-terms` to that script. With the pinned toolchain, it exports
the selected theorem bodies to `proofs.jsonl` beside each package and
checks that every root has a body. Both `leanchecker` and `lean4lean`
must accept the export. `term_replay_packages` and `replayed_term_roots`
count these separately. Roots include derivation and execution results,
so they can outnumber model claims. To repeat the check, take
`proofs.jsonl` and the package's `lean-toolchain` to a fresh directory
with that toolchain installed.

```sh
lake env leanchecker --from-export proofs.jsonl
lake env lean4lean --import proofs.jsonl
```

The exported terms contain the original proofs. The declaration dump
only lists dependencies. Neither can show that the source projection
was faithful.

A compiler with linked proof support can also run the sweep with
`--linked` on native and Wasm32. The counts cover only the manifests
in the sweep.

### Measuring a project's declaration cone

From the same trusted, built Lake checkout, set `HALE` to the Hale
checkout and use the directory containing the project's Lean modules
as `--src`. Install `ijson==3.4.0.post0` in a Python environment for
streaming the audit. Use fresh output directories.

```sh
hale ingest-lean --module Example Example.headline -o seed
python3 "$HALE/scripts/lean-cone-coverage.py" seed batches --src src --output report.json
python3 "$HALE/scripts/lean-cone-coverage.py" seed batches --src src --replay --output repeat.json
cmp report.json repeat.json
```

Keep the project and toolchain pinned across both commands. The script
selects reachable definitions and theorems by module path, including
private names. It invokes `--translate` on sorted batches. Replay calls
`--check-translation` on each batch. The audit still trusts its input dump.

Read `narrow_waists` as a graph measurement. Each count excludes the
named theorem and counts other project declarations that lose every
path from the root if that theorem is removed. Both edge kinds count,
including paths that leave the project and later return.
A theorem may have many direct users yet cut off very little.
`ranked_first_blockers` counts the first refusal for each selected root.
Removing that obstacle can expose others. Only translated claims enter
`independent_proof`. These counts describe the verifier's judgments.
Use `hale verify` with `--check-lean` for a kernel check of the emitted
proofs.

### Verifying a closed, unfolded tower

For a large single-theorem audit, run these commands where the pinned
HaleCore Lean toolchain is installed. Use the original root and the
directory containing `main.hl` and `declarations.jsonl`.

```sh
hale ingest-lean --verify-architecture app My.theorem -o certificate
hale ingest-lean --check-architecture certificate app My.theorem
python3 scripts/check-lean-tower.py app My.theorem certificate
```

The first command checks the exact canonical source one top-level
item at a time and writes a source-only Lean package. Its data
includes all statement and proof calls, even across theory boundaries
and within cycles. The second rebuilds the inputs, compares their
digests and checks the proofs in a fresh directory. Neither command
runs sources from the supplied package. The Python 3.10+ command
independently reconstructs both the Hale text and the packed graph.
It checks correspondence only. Use the Lean check as well.

`MANIFEST.json` records every claim, its execution theorem when
applicable, and the derivation. An effect anywhere in this reachable
graph would violate a headline prohibition. The verifier therefore
refuses flagged graphs. It also refuses folded graphs with changed
topology, missing rows, unreachable extras and hand-edited source.
General Hale applications and negative audit findings still use
`hale verify`. These proofs cover architecture relative to the supplied
dump. They cannot establish a mathematical theorem or authenticate
that dump.

## Understanding an open proof

```sh
hale verify tests/lean/verification/diagnostics.hl --json --lean open-proof
```

Without `--lean-derive`, this command deliberately leaves one claim open.
The clause comes from `Int64.sub_le`. Hale has both `0 <= p1` and
`p1 <= p0` when it tries to prove `p0 - p1 <= p0`. The default fast
check spends five of 1024 proof steps and stops because reasoning about
signed order through wrapping subtraction requires an explicit
no-underflow certificate.

Inspect `proof.obligation`, `proof.assumptions` and `proof.budgets` on
the JSON diagnostic. Group failures by `proof.kind` and use
`proof.unsupported` to distinguish missing operations. The same object
is on the corresponding `not_emitted` row in `open-proof/MANIFEST.json`.
The other claim still gets its own theorem.

Range diagnostics use the same fields. If a loop would need 257
iterations of static unrolling, the projection checks the entire
range first. The `loop_iterations` budget reports 256 configured, zero
consumed and 257 requested. An input-dependent range outside the
supported loop forms reports an unsupported operation without charging
that budget. Other claims in the same file can still be checked.

For recursive comparisons the report also shows the constructor and
the induction hypothesis on each recursive child. In plain verification of
`tests/lean/verification/playback.hl`, `reading` needs more normalization
work on `Row::Next`. The `selecting` comparison stays open without
exhausting that allowance. Both close with `--lean-derive`. A variable
remainder divisor instead stops projection at the affected function.

Passing `--lean-derive` opts into proof-producing algebraic normalization
and guarded signed-word certificates (`HaleIR.Algebra`), discharging
`Int64.sub_le` over the original goal and both hypotheses while still
refuting unguarded wrapping inequalities (such as dropping `p1 <= p0`)
with concrete counterexamples:

```sh
hale verify tests/lean/verification/diagnostics.hl --lean closed-proof --lean-derive --check-lean closed-proof
```

### Algebraic identities and guarded signed bounds over typed domains

In `clipping.hl`, both stages produce a value between 0 and 7. The
separate `refines` claim checks whether clipping twice gives the same
result as clipping once for every signed input. Replacing `clip(clip(x))`
with `clip(clip(x) - 1)` preserves both bounds but changes the result
for input 1 from 1 to 0.

```sh
hale verify tests/lean/verification/clipping.hl --lean clip-proof --lean-derive --check-lean clip-proof
```

Run the escrow settlement and spatial telemetry examples from the
repository root with `--lean-derive`:

```sh
hale verify tests/lean/verification/escrow_settlement.hl --lean escrow.lean --lean-derive --check-lean escrow.lean
hale verify tests/lean/verification/spatial_telemetry.hl --lean telemetry.lean --lean-derive --check-lean telemetry.lean
```

`escrow_settlement.hl` cancels a wrapping 64-bit `nonce_mask` over
`Money` (`quantity Int in cent`) before proving guarded signed solvency
bounds (`0 <= result && result <= gross`), enforces `BasisPoints`
(`Int { range: 0..10001; }`) range premises, and cancels an invertible
odd multiplier (`3 * a - 3 * b == 0 => a * a == b * b`) in `BitVec 64`
while refuting even zero-divisor mutations (`2 * a - 2 * b == 0`).
`spatial_telemetry.hl` proves telescoping affine `PositionMm`
displacements, four-variable rotational energy isometry, bounded
two-dimensional squared-distance nonnegativity, piecewise deadband
clamping, and bounded loop accumulation (`HaleControl.repeatAdd`).

## Exact lengths and positions

For proofs about a buffer, its mathematical length can exceed any
fixed machine representation. A position `i` in a buffer of length
`n` has type `Fin n`. For example, the mirrored position has value
`n - (i.val + 1)`. Two positions that coincide with their respective
mirrors must agree, and such a position requires an odd length.
These are facts about indexing. Applying them to a machine address
requires a separate proof relating that address to the buffer.

The shared index checker returns a proposed closed proposition and
a proof separately. Replay checks the proposition over the full
natural domain. It does not read a source theorem body.

```sh
hale verify tests/lean/verification/positions.hl --lean offsets --lean-derive --check-lean offsets
```

Here the number of four-byte records is only a proof parameter.
Both ordinary functions compute a byte position. Under the declared
bounds on record, lane and count the result lies in the buffer, and
the capacity itself fits a signed word. The checker proves the bounds
of intermediate operations before using the final inequality. The
stride example under `crates/hale-cli/tests/fixtures` applies the
same rule to interleaved channels after a header.

## Value and control proofs

Try the [proof requirements](./claims.md#proof-requirements) from the
repository root with Lean installed.

```sh
hale verify tests/lean/verification/values.hl --lean values.lean --lean-derive --check-lean values.lean
```

The example mixes seven term proofs and one effect claim. Look for
`c_0` in `Proofs.lean`. Its statement compares `x + x` with `x * 2` over
every 64-bit input. Lean receives both expressions before Hale normalizes
them. The package also checks the unsigned range and the abstract control
flow of the selected expressions. With `--lean-derive` the effect claim
adds `c_7_full` over the complete model and `c_7_runs` over running frames.
The latter includes the root itself and calls and deliveries in scope.

With `require refines(all G, spec)`, look for `HaleIR.Refines` in
`Proofs.lean`. The theorem contains the resolved reference and each
implementation as a typed expression. The kernel checks that the list
covers the nonempty group in `Model.lean`, then checks equal returns
under the same input assignment. The compiler still supplies the
mapping from source definitions to expressions.

When the target supports every member, `--lean-artifact` also checks
the linked functions. In `Artifact.lean`, look for `c_N_bytes` for a
single member or `c_N_fF_bytes` for member `F` of a larger group.
Each theorem states `HaleReference.Computes (run linked_F) spec`.
For every input assignment the linked function returns what the
reference body evaluates to. The optimizer may remove the reference
itself. If a member lacks target support, the group retains its
model proof and gets no scalar binding.

For example, in `tests/lean/verification/refinement.hl`, `folded` and
`scale` both implement `triple`. They share the model claim `agreed`.
Run `hale ingest-lean --package pkg --artifact app -o audit` on a
linked package. In `audit/coverage.json`, the claim has one row and
two bindings. Reordering the bindings is fine. Swapping their proof
names or dropping one member fails the audit. Use `--lean-check` to
check that the package still matches your Hale source.

`MANIFEST.json` lists the typed requirements in `obligations`, the
emitted term ordinals in `term_proofs` and refusals in `not_emitted`.
A theorem about the projected return value leaves timing and machine
behavior open. The execution theorem applies to the stated model.

### Checking a quantity and a rounding policy

Run the money example from the repository root.

```sh
hale run tests/lean/verification/denominations.hl
hale verify tests/lean/verification/denominations.hl --lean amounts --lean-derive --check-lean amounts
```

`combine` adds cents. The claim `result == b + a` holds for every
pair of signed 64-bit counts, including sums that wrap. The same
claim is checked separately on `raw`, which adds ordinary integers.
The exact value of a quantity is its signed count times its unit size.
The proof relates count addition to exact addition when the sum fits.
At the largest count, adding one wraps to the smallest count.

`settle` and `quote` use two ways of converting cents to dollars.
The observation for each is within half a dollar of the input, with
an even number of dollars at either tie. Thus -150 cents becomes -2
dollars and 250 cents becomes 2 dollars. Change just one
`half_even` to `trunc` and the compiler reports a disagreement at
99 cents. The two addition claims still have proofs.
`revolutions.hl` exercises a different dimension and divisor.

### From one ray to a sampled image

```sh
hale verify tests/lean/verification/rays.hl --lean rays --lean-derive --check-lean rays
hale ingest-lean --fold-imports --package rays -o ray-audit
```

This orthographic camera looks along the positive z axis. Two emissive
spheres are entirely in front of the camera, with the nearer one entirely
in front of the other. A ray hits a sphere if the squared distance from
its projected center is at most its squared radius. A tangent counts.
The nearer sphere occludes the other. Coordinates and radii are integer
subpixels. To interpret the word computations as plane geometry, keep
coordinates in `[-32768, 32767]` and radii in `[0, 32767]` so squared
distances fit. The proof compares the actual wrapping word expressions
even outside these scene assumptions.

The `radiance` claim compares a running-total implementation with a
separate reference. The `exposure` claim bounds the contribution of one
ray. The command prints a small P2 gray map, using the four subpixels
of each pixel as possible origins. Each ray consumes a fresh draw from
`std::rand::next_int(4)` with replacement. The same subpixel may be
chosen several times. Scaling the P2 maximum by four preserves the
exact pixel sums without rounding.

For sampling, choose a finite list of ray origins per pixel and hold the
scene fixed. The target is its mean reference intensity. The generated
`c_0_sampling_0` theorem covers any positive sample count. Draw
independently and uniformly with replacement from each list. Under
exact combination of signed chunk sums, the expected estimate equals
the target. Its mean squared error is the population variance divided
by the number of rays. Expected absolute error converges to zero.

When you run `hale ingest-lean --package`, Hale checks each sampling
row against the compiled proof before reporting coverage. The proof
name includes a digest of the complete row, including scene geometry,
numerical bounds and assumptions. Hale also checks how the generated
theorems depend on each other. This catches drift in a trusted generated
package. The compiler remains responsible for describing the theorem
accurately. For an older package without these labels, regenerate it
from the original program with `hale verify main.hl --lean pkg --lean-derive`
before auditing it.

Here the compiler can discharge the signed-sum condition from
`exposure`. Look for `c_0_sampling_0_capacity` in the package. It
connects the intensity expression to the member selected by the
refinement and uses the independently checked range 16 through 224.
A zero-seeded chunk may contain up to 41,175,768,021,673,106 rays,
which covers each four-ray exposure.

Look for `c_0_sampling_0_output` to see how this applies to `main`.
For every tape of valid random answers the model prints three header
lines followed by the 64 reference totals in row order. The output
proof covers the actual nested loops and the position of each
`println`. It requires no assumption about randomness for this
pointwise statement.

Inspect `sweep_0_0_source` to see the ordered range loops and the
arguments passed to the update. The theorem `c_0_sampling_0_command`
checks that these lexical bindings produce exactly the projected
sequence of draws and writes. It covers every valid answer tape and
rejects a missing, extra or out-of-range answer at any pixel.

The trace in `c_0_sampling_0_trace` records 323 calls on a successful
run. The command writes the three header lines, then draws four times
and writes one line at each of the 64 pixels. If the first pixel write
fails, the completed prefix contains three lines and four answers.
The result records the attempted line, the error and the host state
after that call. If a draw fails, its requested bound remains visible
and there is no answer for that call.

This rule requires a valid tape for successful draws, line writes
that commit atomically and a host that stops on the first error.
A refusal can change host state. Partial byte writes and the concrete
error behavior of the runtime require separate evidence.

`tests/lean/verification/ray_crew.hl` draws the same image with two
`pinned` workers. Each traces every other row and sends a cell's
position and total to an `Image` locus, which prints after 64 messages.
Its package has `c_0_sampling_0_crew` in place of the trace: in every
order of draws, sends and deliveries, the program prints nothing or one
image, and that image is the reference's for the answers the workers
took. Start both workers with `first: 0`, or print after 63 messages,
and the theorem is gone from the package. `claim_crew.hl` splits the
draws of each cell between three workers instead. The proof is about the
source. It assumes that a message arrives unchanged and at most once, and
it doesn't show that every message arrives.

To check the linked Wasm32 command as well, build the same source
with the same target and supply the emitted module.

```sh
src=tests/lean/verification/rays.hl
hale build "$src" --target wasm32 --lean-derive -o rays.wasm
hale verify "$src" --target wasm32 --lean-derive --lean rays-linked \
  --lean-artifact rays.wasm --check-lean rays-linked
hale ingest-lean --fold-imports --package rays-linked --artifact rays.wasm -o rays-linked-audit
```

`command_rendered` checks the exported wrapper, both loop backedges,
the inlined computation, signed decimal stores and calls, teardown and
exit code zero. Each accepted draw slot contributes once. The checker
compares its contribution with the reference at every position and
every possible answer. This permits a different addition order while
preserving the full sequence of bounded draws and written lines.
The proofs of the two private functions still quantify over all word
inputs, including those outside the image.

This command profile accepts two nonempty rectangular ranges, inlined
independent summands and a single signed line per cell. It assumes a
validated module, the linked runtime symbols and their contracts,
a fresh instance calling `main(0,0)` with zeroed BSS and available
stack, no reentry or other writes to observed storage, successful
bounded draws and faithful line output.
The generator law and the behavior of failing host calls remain open
at the linked boundary. The convergence result still requires the
source distribution and exact recombination assumptions. This build
uses scalar integer instructions. The reader rejects floating point
arithmetic, SIMD and parallel dispatch in the observed computation.

A native build is checked the same way on Linux x86-64 and macOS
ARM64. Leave out `--target`:

```sh
hale build "$src" --lean-derive -o rays
hale verify "$src" --lean-derive --lean rays-native \
  --lean-artifact rays --check-lean rays-native
hale ingest-lean --fold-imports --package rays-native --artifact rays -o rays-native-audit
```

Here `command_rendered` is about the linked `main` as
`HaleRaster.Native.read` reads it. The start of the runtime, the three
header lines and the teardown run on numbers. One cell is read from
its first instruction with the registers as inputs: each call of
`lotus_rand_next_int` with the bound 4 is a new input, a branch on a
draw is followed on both sides to where they meet, and the `printf`
of the total ends the cell. The total has to split into four
summands, one for each draw, and each is compared with the reference
at all 64 positions and all four answers. The code that counts the
two loops is read once as well, as tests on its counters, and has to
come back to the cell 64 times before it leaves for the teardown.

The compilers do not agree on the shape. On ARM64 the four draws are
unrolled, and on x86-64 an inner loop makes them: the reader follows
that loop while its counter is a known number. Neither is named in
the theorem, which is about the summands and the lines.

The native row lists its own conditions: faithful symbol names and
runtime contracts, one entry of `main` on a valid stack, successful
bounded draws, and `puts` and `printf` that write their line and
nothing else. The runtime is taken to be quiescent. Each loop tests
the runtime's draining flag before it goes round again, and the
reader takes that word, like the other guard words of the image, to
be zero. The generator's distribution, the host's output calls and
the runtime routines stay open. A cell that uses floating-point
arithmetic, a vector register or another thread is not read: the
command is then left open, with the reason in
`coverage.open_command`.

For a renderer that shades in floating point, the package states what
such a cell will be held to, in `HaleRaster.Numeric`. A shade is the
comparisons and values one draw's contribution is made of, as
floating-point operations in the order the code performs them, each
rounded to the nearest binary64 value. `errorsB` checks, at all 64
positions and all four answers, that every comparison comes out as in
the exact scene and that the chosen value is within a tolerance of the
scene's. A shade that multiplies each value by the double nearest one
tenth and then by ten is refused at tolerance zero and accepted at one
part in 2^44: the two roundings are visible. No reader produces a
shade from linked code yet, so this is a statement to meet and not yet
a linked claim.

The proof in `c_0_sampling_0_frames` reads the signed totals directly
from the lines in the trace. Each new frame starts with the host state
left by the preceding one. If any frame stops early, no pixel gets a
reading, even a pixel written before the error. A malformed total at
one pixel also invalidates the whole frame. A complete history
yields the exact rational average of the signed totals divided by four.

For repeated images hold the scene fixed. Suppose each pixel receives
independent uniform draws across all frames. Combine the printed totals
in a wider type and normalize by four times the frame count. The
expected sum of squared errors over the whole frame equals the sum of
pixel variances divided by that same count of rays per pixel. The
expected sum of absolute errors tends to zero. The proof makes no
claim that a particular random generator satisfies this law.

For this scene the compiler also evaluates all 64 coordinates and
all four possible ray origins. The kernel checks the sum of squared
error expectations in `c_0_sampling_0_error`. The variances add up
to 67,296. With four draws per pixel, one frame has expected total
squared error 16,824 in squared intensity units. Averaging F frames
under the same draw assumptions divides this value by F.
For the decoded lines, `c_0_sampling_0_recorded` proves the same
error formula and convergence in expectation. Its `observed` field
compares the decoded value at every pixel directly with the camera
average for that seed. A zero-width image cannot satisfy the camera
relation. Every seed must produce all F frames. Discarding failed
runs can bias the result.

The compiler checks the projected geometry in `c_0_sampling_0_visibility`.
All the coordinate calculations and squared distances for these rays
fit in signed words. Of the 256 possible rays, 49 see the nearer sphere,
61 see the other sphere and 146 miss both. The counts include 20 rays
that hit both spheres and 16 tangent to at least one sphere. A tangent
to a hidden sphere still counts. These are counts over all possible
origins, independent of the random answers in any one run.

Look for `c_0_sampling_0_depth` to interpret the same priorities along
a ray. The camera starts at depth zero. Give the two spheres center
depths 6 and 17. The checked bound on the squared radius minus the
squared distance in the image plane is 25, so every point in either
sphere is at most 5 depth units from that sphere's center. The slabs
[1, 11] and [12, 22] are disjoint. The theorem covers any placement
with this separation. If a ray sees a sphere, it intersects that solid
in front of every other solid it intersects. Otherwise the ray misses
them all. The model includes tangencies and uses rational depths for
this discrete orthographic scene.

The compiler also reconstructs the scene from the margins.
Inspect `camera_0_0` and
`c_0_sampling_0_scene`. The camera visits rows before columns, so
its centers are written as [8, 5] and [7, 10] in row-column order.
The inferred subpixel grid is 2 by 2, the squared radii are 16 and
25 and the background is 16. The proof checks even those parts of
the second sphere that the first sphere hides. The image target now
has a definition using the camera alone. Its expected intensity and
error come from uniform draws over the four subpixels at each pixel.

This camera is one possible explanation of a finite set of samples.
Another observation grid or a continuous scene needs its own proof.
If a layer becomes elliptical, the spherical fit may fail while the
image proof over ordered signed scores continues to hold.

To connect a finite source of random inputs, inspect
`c_0_sampling_0_marginal`. Give every possible seed the same weight.
At one pixel there are 256 ordered sequences of four subpixels. If
every sequence occurs equally often over the seeds, that pixel has
the required distribution for one frame. Check this at each pixel.
Different pixels may even share an entire tape. Within a pixel, using
one draw four times gives the wrong distribution, even when each
individual draw is uniform.

For F frames the same check concerns sequences of length 4F. A fixed
finite set of seeds cannot realize every such sequence for arbitrary
F. The limit theorem quantifies over a family of populations. The
concrete random source and its failure modes remain external proof
obligations. The generated host theorem also accepts approximate
readings whose error varies with hidden seed state. A missing reading
fails its premise even at a pixel whose expected value is zero.

For an approximate intersection test use the squared radius minus
the squared distance as the score. Exact scores work everywhere. An
approximate score must differ by strictly less than the absolute
exact score, so a tangent must use an exact zero. This suffices to
preserve which sphere is visible. A bound of η on selected intensity
error and δ on the final normalized output error gives a per-pixel
tolerance of η + δ. This relation requires successful observations at
every step. When the combined tolerance tends to zero over successive
frames, the expected total absolute error again tends to zero. A
fixed display tolerance only provides a bound.

An implementation may rearrange rays into chunks when it accounts for
every copy and each final chunk sum fits. To bind another implementation,
prove `HaleIR.Sampling.Close` for its pixel observations. The theorem
transfers this numerical tolerance to the reference and bounds the
resulting mean squared error. Missing pixels fail the relation. A
shrinking tolerance retains convergence. The compiler leaves the
generator, host I/O and target arithmetic for separate verification.
The same proof also accepts a bounded display error across the image.
With 64 pixels and absolute tolerance d, the expected sum of squared
errors is at most twice the exact value plus 128 × d².

### Recursive data

For an example over recursive data, run

```sh
hale verify tests/lean/verification/expression.hl --lean expr-proof --lean-derive --check-lean expr-proof
```

The ordinary Hale definition `interpret` gives the result to compare
against. The implementation `compiled` builds instructions and executes
them. A proof restricted to the initial empty stack would say too little
about recursive calls. The compiler discovers an equality for every
expression, continuation and stack. Executing the generated instructions
has the same result as resuming the continuation with the interpreted
value pushed onto the stack. It proves each constructor case and
specializes the equality to the original empty context.

Look for `HaleIR.ReturnsLike` and the generated `induction_` theorem in
`Proofs.lean`. The equality holds for all finite trees of the declared
type. Swapping the subtraction operands gives a counterexample on two
literal leaves.

For recursive results, look for a second root `c_N_projection`.
It names a program of typed calls and shows that each call evaluates
to the result used in the proof, for every input. In the expression
compiler this covers all six functions. In particular, the nested call
that constructs a continuation must supply the correct argument to the
outer call. A changed subtraction in the execution alone invalidates
the projection even when the original equations still agree.

A recursive decoder can also carry state from one call to the next.
In `tests/lean/verification/sliding_window.hl`, run verification with
`--lean-derive` and look for `Makes` in `c_14_projection`. Every call to
`streamCheckedWindow` reached from `checkedWindowed` receives the original
window. When that window is zero, its history is empty. The proof
covers arbitrary finite inputs, including calls made after a copy.
It says nothing about the history length for a positive window.

The expression compiler example makes an assertion before printing.
The structural command projection keeps both sides of that check
and the expression passed to `println`. A different literal in
`main` can make the assertion fail while the compiler and interpreter
still agree on every tree. `c_0_command` checks the entry against
`HaleIR.Equations0.commandResult`. It yields `some 17` for this
example. A failed assertion gives `none`, so the print is never
reached. This describes the source program.

The manifest's `outcome` field names a second theorem, `c_0_outcome`.
Its `specifiedResult` uses the interpreter in place of calls to the
compiler. The proof uses universal equality on every argument, including
calls inside guards. This makes the original check reflexive. An extra
assertion that the answer equals 18 still fails. Its failure remains
visible even if two implementations satisfy the same refinement claim.

To connect the expression compiler to a command, look up `compiled`
and `interpret` in `structural_projections[0].functions` in
`MANIFEST.json`. Their indices identify the `word_transfers` entry.
Its theorem takes an input decoder and two proofs under the same
precondition. The decoded call must return the observed word. The
command must print that word in signed decimal followed by a newline
and exit with status zero. The theorem then gives that exact command
behavior for the interpreter's result. The package audit checks the
types of the closed command proofs and both premises of the print
transfer in order.

On Linux x86-64 and macOS ARM64 the command itself can be checked in
the linked file:

```sh
src=tests/lean/verification/expression.hl
hale build "$src" -o expr
hale verify "$src" --lean expr-linked --lean-derive --lean-artifact expr --check-lean expr-linked
```

Lean follows the instructions of `main` and of the functions it calls,
including the loops and the arena blocks that hold the instruction
list and the stack. `command_prints` in `Artifact.lean` then says that
this file prints the interpreter's word, 17, and exits with status
zero. The run also has to pass the program's assertion, and every
linked call of a source function has to match a call that
`command_calls` proves the source makes. A binary that reaches 17 from
a different expression is refused.

`tests/lean/verification/freight.hl` is an unrelated program checked
the same way. It prices the legs of a delivery route and prints a
negative total.

A command prints one word, and a function under a claim may return a
list. `main` can then reduce the list with a function of its own, as
`summary` does in `tests/lean/verification/stop_sheet.hl`. No claim has
to name that function. Lean follows its linked code too and compares
each of its calls with the source, so an error in the list that the
reduction hides is still refused.

For Wasm32, check the same expression against the entire linked module.

```sh
src=tests/lean/verification/expression.hl
hale build "$src" --target wasm32 -o expr.wasm
hale verify "$src" --target wasm32 --lean expr-wasm --lean-derive \
  --lean-artifact expr.wasm --check-lean expr-wasm
hale ingest-lean --fold-imports --package expr-wasm --artifact expr.wasm -o expr-audit
```

`command_input` checks how to read the expression from live arena
blocks. The ordered calls made by `main` must have the expected
arguments and results, even when switching to another input would
print the same number. `command_checked` also requires the assertion
to pass and the export to return zero. The host must render the signed
argument with one newline. The same check on
`tests/lean/regressions/wasm-weights.hl` gives `-13`.

The same Wasm commands work with `stop_sheet.hl`. The export prints
`162435` and returns zero. With `returned_values` in the command
record, Lean checks the complete returned sheet in live memory before
`summary` reads it. Adding a minute to each time and subtracting it
in the summary leaves the line unchanged. The proof rejects that
module because the returned times differ. A command in this case
prints once and has no assertions. Each call of a retained source
function must match a call in the source trace. Inlining can change
the number of calls.

The linked proof covers the expression in `main`. The equality for all
expressions is still a theorem about the source, so its ordinal stays in
`model_only_ordinals`. The runtime's allocator, its assertion counter
and `printf` are trusted under the assumptions in `requires` and `host`.

The program and equation both depend on the compiler reading the
resolved source correctly. The proof covers pure calls and their
return values. Linkage, storage and the actual output command have
separate obligations.

## Checking the inlining of a call

Run `hale verify tests/lean/verification/routines.hl --lean routines --lean-derive --check-lean routines`.
The example passes its arguments in reverse order, saves an intermediate
value, updates a local and checks an early return. In `Proofs.lean`,
`r` definitions retain the order of the operations. The corresponding
`b` definitions are word expressions over the original parameters.
Each `projection_` theorem checks the return for every input. Each
`execution_` theorem compares the two routines on that observation.

The projected declaration table checks each callee's identity, arity
and body even when a caller ignores its reply. Each `substitution_`
theorem covers changes to a resolved dependency that preserve its
result on every input. The `replaces_` theorem uses the execution
comparison to justify replacing calls to that member by calls to
the reference. Its `inCaller` field takes the caller's `substitution_`
proof and returns the same result projection for the changed caller.
See `tests/lean/verification/callee_binding.hl` for calls of different
arities on both arms of a branch. This is a proof about a pure program
in the model. The compiler still emits the original operations.

With `--lean-derive`, `calls_` ties every nested call to a typed
caller–callee pair and a call step in the full model. A missing
typed pair or skipped derivation leaves the pure result evidence
available on its own.

`tests/lean/verification/qualified_calls/main.hl` uses a local
`adjust` and imported functions of the same name. The two libraries
each call `math::translate` under a different import of `math`.
The typed call rows retain the selected declarations. Replacing
`east::adjust` with `south::adjust` refutes `separated` at zero
while preserving `retained`.

An expression-level comparison can survive a gap in execution coverage.
Look for both projections and the specific execution comparison before
using it as a result guarantee for the two routines. Calls to the same
helper alone imply no such agreement.

## Checking packed bit fields

In `tests/lean/verification/lengths.hl`, one writer assembles four bytes
and another computes the fields with word operations. They must both
match `fields`. The layout comes from [RFC 1951 section 3.2.4](https://www.rfc-editor.org/rfc/rfc1951#section-3.2.4).
The low 16 bits carry the length. The high 16 bits of the pair carry
its complement. A separate claim checks the discrepancy mask on
arbitrary inputs, including pairs neither writer would produce.

Run `hale verify tests/lean/verification/lengths.hl --lean lengths --lean-derive --check-lean lengths`.
In `Proofs.lean`, `HaleIR.Bits.checked` checks the Boolean expression
for each bit against the original words. Changing the complement mask
breaks the writer comparison and the check on the generated pair.
The other writer's recovery law and the reader comparison still hold.
The claims cover these fields after alignment. They leave stream
parsing, capacity checks and the surrounding zlib format open.

The same four claims are checked on the linked code. Build the program
and add `--lean-artifact`. For Wasm32, pass `--target wasm32` to both
commands and use `lengths.wasm` as the output and artifact path.

```sh
hale build tests/lean/verification/lengths.hl -o lengths.bin
hale verify tests/lean/verification/lengths.hl --lean lengths --lean-derive \
    --lean-artifact lengths.bin --check-lean lengths
```

The compiler does not keep the shape of this code. `bytes` builds its
word from two bytes and their complements in the source, and on x86-64
it is a zero-extension, a shift, an or and one exclusive or with
`0xffff0000`. So `Artifact.lean` does not try to rewrite one into the
other. It reads the instructions into an expression, gives each of its
64 output bits as a small circuit over the input bits, does the same
for the source body, and compares the two circuits as functions.
`HaleWord.bits_agree` then says the linked entry returns, on every
input, what the model's evaluator gives for the body. Change one bit
of a constant in the linked function and the comparison fails, and
with it the artifact proof. This works on Linux x86-64, macOS ARM64
and Wasm32 for functions made of masks, constant shifts, or, exclusive
or and complement.

On Wasm32 the compiler can duplicate the low sixteen bits by multiplying
them by 65,537. The reader checks that the two copies occupy disjoint
bits before treating the product as a bitwise or. With a wider mask
the copies could overlap and the addition could carry.

## Checking precision loss

```sh
hale verify tests/lean/verification/quantized.hl --lean dot-proof --lean-derive --check-lean dot-proof
```

The two functions compute a two-element dot product. Each byte represents
its unsigned value minus 128. The reference keeps all eight bits of each
weight. The second function clears the low three bits. The claims bound
both accumulators and the difference between the actual computations.

The checker finds a shared activation in each product. The activation
lies between −128 and 127, and the discarded part of the weight lies
between 0 and 7. This gives an error of −896 through 889 per term.
The generated `signed_1_0_0` proves the signed integer error for both
terms together lies between −1792 and 1778. The subtraction fits even
before accounting for cancellation, so a small wrapped result cannot
hide a large error. Both endpoints occur in `main`.

The calibration fixture uses a different, noncontiguous mask and puts
the shared gain on the right. Both examples check results of pure
word computations. Loading the correct weights, owning the storage
and executing external code require separate evidence.

## Checking array accesses

```sh
hale verify crates/hale-cli/tests/fixtures/strided/main.hl --lean samples --lean-derive --check-lean samples
hale ingest-lean --fold-imports --package samples -o samples-audit
```

The example reads positions 1, 3 and 5 of a six-word buffer. It
computes the subscript in a loop, passes it to a helper and swaps
argument order in a wrapper. Lean recomputes the indices and checks
the original parameter position and element of each load. Two reads
of the same word share a value. Even a discarded load has to be safe.

The `buffers` rows of `MANIFEST.json` point to `bounds_F` proofs.
These include two distinct facts. Every recorded index is in bounds.
Given a valid layout and the caller's permissions, each byte read is
reachable in a live allocation. A private allocation requires its owner.
With only read operations the returned result leaves memory unchanged.
A change to the arithmetic bound can break the result claim while the
load proofs still replay. A data-dependent subscript needs further
evidence and leaves the affected function open.

## Checking an external computation

```sh
hale verify tests/lean/verification/weights.hl --lean weights --lean-derive --check-lean weights
hale ingest-lean --fold-imports --package weights -o weights-audit
```

Two four-element arrays hold signed offset-binary inputs and weights.
A loop computes a full-precision dot product. A second loop keeps the
five high bits of each weight. The program writes the second product
to the caller's middle output word, reads it back and subtracts it
from the first product. The signed difference is between −3584
and 3556. This holds for every pair of arrays. The endpoints occur
in the sample program.

The `store_F` proofs for `inference` and `residual` follow that
assignment through the call. The output is parameter 0 in the helper
and parameter 2 in the caller. Both use index 1. Given a byte encoder
and decoder that round trip every word, the observed result comes from
the updated memory and only the eight specified bytes can change.
With live storage and a private destination separate from the inputs,
all the input bytes remain intact. `tests/lean/verification/word_copy.hl`
demonstrates a calculated destination and two subsequent reads.

For a little-endian byte heap, `bytes_F` supplies the codec and
expresses the update with the linked backend's `HaleMemory.replace`.
Its premise is `base.toNat + 8 * N ≤ 2^64` for each array, where
`N` is its declared length in words. This includes the output.
The theorem describes memory and leaves instruction selection and
target-specific limits to the backend.

The `execution_F` theorem compares two views of the function.
`source_F` keeps the local bindings, ordered calls, reads and writes.
The buffer model substitutes the arithmetic into the result and
assigned words. Lean checks that both yield the same value and the
same final memory, including in-place input and output aliases.
This uses the ordered operations supplied by the compiler. Source
extraction remains trusted. Lean computes each range's indices from
the original bounds and checks that every index was consumed.

Start at `transfer_1_0` in `Proofs.lean`. It ties the input reads,
the actual byte write, the bound on the decoded output relative to
the reference and the ownership and frame proofs together. In
`MANIFEST.json` the corresponding `external_transfers` row names
the assumptions for each observation separately.

A caller can also substitute an external result. For example, if the five-bit product minus a device's
returned result lies in [−2, 2], the eight-bit product minus that
result lies in [−3586, 3558]. A failure has no numerical guarantee.
The host can separately show that writes stay outside the input
allocations, which preserves the inputs on success and failure.
With that guarantee a fallback evaluation of the five-bit product
after failure still meets the original [−3584, 3556] bound, including
the word it writes when a round-trip codec is supplied.
`HaleIR.Buffer.Store` gives one way to prove this for a single output
word. The claims do not assert that a particular device, mapping or
language binding implements these contracts.

## Checking packed weights

In `tests/lean/verification/packed_weights.hl`, eight activations share
one `Int` and eight weights share a second. Calls select individual
bytes with shifts and masks. The reference retains each weight byte.
The approximation retains its top four bits while keeping the same
byte layout. The reference minus the written dot product lies between
−15360 and 15240. These bounds are separate claims so each search
fits the interval budget. Tightening either by one refutes just that
claim. The example also isolates the most significant byte at runtime.

The `execution_F` root checks call evaluation, the four loads from
two input words, the store and its readback. A host still has to
establish the actual mapping and lifetime of the byte arrays.

## Checking a vector of written results

```sh
hale verify tests/lean/verification/layer.hl --lean layer-proof --lean-derive --check-lean layer-proof
hale ingest-lean --fold-imports --package layer-proof -o layer-graph
```

The two channels in `layer.hl` read the same inputs and different
weights. The result claim bounds the sum of the two errors. The
compiler also keeps each independently proved difference and checks
it against the actual word in the final array. Inspect the
`external_transfers` entry in `layer-proof/MANIFEST.json`.

| Write slot | Array index | High weight bits kept | Reference minus decoded word |
| --- | --- | --- | --- |
| 0 | 2 | 6 | [−768, 762] |
| 1 | 0 | 5 | [−1792, 1778] |

The order of the writes differs from the order of the array indices.
The byte projection proves the middle word is untouched.
`transfer_buffer_1` covers both observations under the same array extent
condition as the single-word example. Its `device` rule uses a
single external status and heap. On success a bound for each
device error adds to the corresponding row. On failure a private
output separate from the inputs and a write footprint confined to
those words suffice, with a valid layout, to preserve the inputs
for fallback. A host must still supply the actual device contracts.
Tightening the aggregate limit from 2540 to 2539 refutes the claim.
Both component proofs and the footprint still replay independently.

Try `tests/lean/verification/spread.hl` for a partial result. A loop
writes three words at indices 1, 3 and 5. Only index 3 has an explicit
comparison with the reference. Its interval is [0, 3]. The report
lists slots 0 and 2 in `unresolved_slots` and sets `complete` to
`false`. The aggregate result proof and all three store bounds still
hold.

## Rounding packed weights and repeating the computation

```sh
hale verify tests/lean/verification/rounded_layer.hl --lean rounded --lean-derive --check-lean rounded
hale ingest-lean --fold-imports --package rounded -o rounded-graph
python3 scripts/check-rounded-layer.py
```

Each input word holds four offset-binary bytes in its low 32 bits.
The two filters round signed weights to multiples of eight and sixteen,
respectively. They add half a step and clear the low bits. This chooses
the higher multiple on ties, including negative weights. The accumulator
uses signed Hale words. No target vector arithmetic is assumed.

For the first channel the original weight minus the rounded weight lies
in [−4, 3]. Multiplication by an activation in [−128, 127] and addition
over four lanes gives [−2032, 2048]. The second channel's error lies in
[−4064, 4096]. The sum lies in [−6096, 6144]. The component bounds are
checked against the actual decoded outputs at indices 1 and 3.

Start with `trajectory_0` in `rounded/Proofs.lean`. It uses the
ordered calls in `execution_0` and the signed bounds, memory and
external contracts in `transfer_buffer_0`. Its proof feeds the
updated memory of every call to the next invocation.

You can also save `output[1]` immediately after writing it, before
writing `output[3]`, and use the saved word in the return expression.
Lean checks that the second store cannot change the first word.
The two error bounds and the repeated-call guarantee still hold
under the same assumptions. A later store to the same position
would need a different proof.

With `--lean-derive`, inspect `buffer_calls_0` beside that trajectory.
It includes the same `execution_0` proof and checks every selected
caller and callee against the typed sites and model edges. The list
keeps repeated calls and the nested calls to `component`, including
those in pure expressions. Source extraction and specialization of
array arguments remain compiler responsibilities.

The frame theorem keeps indices 0, 2 and 4 unchanged across any number
of calls. With a fixed valid layout, nonwrapping extents and a private
destination separate from the inputs, every reported result on another
call equals the first and satisfies the same bound. This assumes no
intervening updates. It imposes no behavior on an external device.
The example operates on packed input bytes. It computes the lower
precision values after loading them. The Python check runs the same
40 calls on native and Wasm. It compares every written and untouched
word, the inputs and the return against an integer division reference.

In `tests/lean/verification/dither.hl`, the bias comes from another
input and the two cleared bits are separated. The same rules prove a
signed error in [−3, 10].

## Checking array code after the linker

The bounds and the order of stores above are facts about the source.
On Linux x86-64 and macOS ARM64 the same package can hold the linked
instructions to them:

```sh
hale build tests/lean/verification/settlement.hl -o settlement
hale verify tests/lean/verification/settlement.hl --lean pkg --lean-derive \
    --lean-artifact settlement --check-lean pkg
hale ingest-lean --fold-imports --package pkg --artifact settlement -o graph
```

`settle` posts two charges to a page the caller chooses. That page can
be the one the amounts are read from, so a compiler that moved a store
above a load would post a different amount. Start with the row for
`settle` under `artifact.buffers` in `pkg/MANIFEST.json`. It names a
theorem, `carries_2`, which says that every run of the entry returns
the source's word, leaves the source's bytes in the three arrays and
touches no byte outside them. It holds for every placement of the
arrays, one page passed three times included.

The row's `requires` list is what the theorem leaves to you and to the
runtime: the arrays are live for the call, they do not overlap the
function's own stack frame, and the arena calls return without writing
to them.

Change one store in the binary and the proof is refused, although the
source has not changed. A row with status `open` says why an entry was
not followed, and the claims about the source stand without it.
Compilers move two or four words at once in a vector register, and such
copies are followed: `conveyor.hl` in `tests/lean/verification` shifts
words within one array that way. Vector arithmetic on parts of a word
is not, and neither are the AVX-512 instructions a tuned build may use.
For x86-64, add `--target-cpu portable` to the build so that the code
does not depend on the machine that built it.

Hale does not check a fixed array's subscript when the program runs. A
subscript past the end reads or writes whatever lies there. `bounds_F`
rules that out for the source, and `carries_F` for the entry. A
function without `bounds_F` or `returns_F` has no such guarantee, and
one without `carries_F` has it for the source alone.

### Copies that overlap and guarded writes

Claim `terminates` for a function that takes a subscript from its
input. For an array function the claim includes that every access stays
in its array:

```hale,fragment
fn repeat_stitches(row: [Int; 8], back: Int) -> Int {
    if back < 1 || back > 4 { return 0 - 1; }
    for i in 4..8 { row[i] = row[i - back]; }
    return 4;
}

group repeats = { repeat_stitches };
claims {
    knitted: require terminates(all repeats);
}
```

With `back` below four, the loop reads words it has just written, so
the copies have to happen in order. Change the guard to `back > 5` and
`hale verify` refuses the claim, because `row[4 - 5]` is outside the
array. The tests that count are comparisons with literals. A test of
one end is not enough: `at < 4` holds for every negative `at` too.

In the package, `returns_F` is the theorem behind the claim, and
`carries_F` holds the linked entry to the same steps. An entry that
refuses a distance the source accepts fails that proof, and so does one
that writes before it has tested its input. `berths.hl` beside
`pattern_fill.hl` in `tests/lean/verification` has a swap in place and
a guarded write.

The length can come from the input as well. This is the copy of a
dictionary coder, where a length beyond the distance repeats words that
the same call has just written:

```hale,fragment
fn expand(window: [Int; 8], back: Int, length: Int) -> Int {
    if back < 1 || back > 4 { return 0 - 1; }
    if length < 0 || length > 4 { return 0 - 2; }
    for i in 0..length { window[4 + i] = window[4 + i - back]; }
    return length;
}
```

Without the test of `length > 4` the claim is refused, since the fifth
round writes past the window. A loop may also branch in each round, or
return from the middle, as the searches in `shelves.hl` do. The routine
has a step for every round of every path, up to 128 in all, so this is
for short buffers. Where the compiler turns the loop into a call of
`memset` or `memcpy`, `returns_F` still holds and the report lists the
linked entry as open.

## Multi-stage quantized pipelines, saturation and memory-mapped weights

```sh
hale verify tests/lean/verification/spectral_filter_bank.hl --lean bank --lean-derive --check-lean bank
hale ingest-lean --fold-imports --package bank -o bank-graph
hale verify tests/lean/verification/accelerated_classifier.hl --lean accel --lean-derive --check-lean accel
hale ingest-lean --fold-imports --package accel -o accel-graph
```

In `tests/lean/verification/spectral_filter_bank.hl`, Stage 1 decodes
quantized samples and FIR taps, compares a sequential accumulation loop
against a permuted pairwise sum via `HaleIR.Algebra.eq_of_norm` and
`HaleIR.Range.byEqual`, rescales with offset-binary round-to-nearest
logical right shifts (`HaleIR.Range.shr` and `shrDiff`), and saturates
intermediate sub-bands to `[−128, 127]`. Stage 2 mixes the intermediate
buffer with Stage-2 filter gains and saturates output band energies to
`[0, 255]`. Bilinear product error (`byBilinear`, `byBilinearAlt`) and
compositional clamp rules (`IsClamp`, `clampBounds`, `clampBothDiff`,
`clampRightDiff`) keep overflow and clipping obligations explicit.

Inspect `mapped_weights` and `buffer_pipelines` in `MANIFEST.json`:

- `mapped_transfer_buffer_F` (`HaleIR.Buffer.Mapped.ScatterTransfer`)
  and `mapped_dispatch_O_E_F` (`dispatchedMapped`) partition array ports
  into Hale-arena allocations and external read-only memory-mapped byte
  spans disjoint from the private output allocation, preserving mapped
  weight spans across single calls, repeated trajectories and device
  fallback without assuming arena handles for mapped weights.
- `pipeline_P` (`HaleIR.Buffer.Pipeline.Composed`) composes Stage 1's
  intermediate stores in `mid_port` with Stage 2's reads into `out_port`
  under explicit `Fits` and `Separated` premises, certifying end-to-end
  error against the full-precision two-stage reference alongside
  unconditional Stage-2 output saturation ranges (`output_ranges`) that
  hold on any intermediate heap. Because a legal Hale caller can alias
  an intermediate array parameter with a Stage-2 input array, an
  ordinary `require ensures` claim over the unseparated two-stage
  wrapper stays open; `pipeline_P` stands independently as a conditional
  component theorem.
- In `accelerated_classifier.hl`, `pipeline_accel_P`
  (`composeAcceleratedStage1`) composes a Stage-1 external `@ffi("c")`
  accelerator dispatch with Stage 2: under the Stage-1 write-frame
  premise alone, Stage 2's `[0, 255]` output saturation and outer byte
  frame hold even on untrusted device outputs, while nonzero status
  failure recovers the exact two-stage full-precision error bounds.

## Auditing an application with a linked record and an array result

The following example combines the declarations and two claims in
`weights.hl` with the existing `Sampler` entry point in `record.hl`.
Run from the checkout with a native Hale toolchain.

```sh
work=$(mktemp -d)
fixtures=tests/lean/verification
sed '/^claims {/,$d' "$fixtures/weights.hl" > "$work/main.hl"
sed -n '/^claims {/,/^}/ { /require ensures/p; }' "$fixtures/weights.hl" > "$work/laws"
sed "/^    claims {/r $work/laws" "$fixtures/record.hl" >> "$work/main.hl"
cd "$work"
hale build main.hl -o app --target-cpu portable
hale verify main.hl --lean pkg --lean-derive --check-lean pkg --lean-artifact app
hale ingest-lean --fold-imports --package pkg --artifact app -o graph
```

Inspect `graph/coverage.json` under `package.claim_rows`. Ordinals 0
and 1 have model proofs with empty `bindings`. Ordinals 2 through 5
also have native artifact evidence for the record. The artifact does
not bind the array proof. A backend must still identify the actual
input layouts and arithmetic and establish any external contracts.

## Checking a decoder with a finite input field

In [the fixed Huffman alphabet](https://www.rfc-editor.org/rfc/rfc1951#section-3.2.6),
a decoder may need up to nine bits. Shorter codes leave bits belonging
to the next symbol. `tests/lean/verification/fixed_codes.hl` compares
the readers for every prefix, including all possible suffix bits.
A successful physical read reports both the symbol and how many bits
it consumed. Reserved codes yield a negative result. The example
separately checks the canonical code round trip and reversal of the
nine wire bits. These are component results for the fixed alphabet.
They assume a full lookahead and leave stream truncation, length and
distance expansion and dynamic trees to the enclosing codec.

Run `hale verify tests/lean/verification/tariff.hl --lean tariff --lean-derive --check-lean tariff`
to see the same proof on a capped charge. Both implementations use
`(a - b) & 63`. The generated `HaleIR.Bits.masked` proof checks
64 possible field values and substitutes the original subtraction
back into both expressions. The comparison covers every pair of
64-bit inputs, including those where subtraction wraps.

The linked code of `charge` is checked the same way in spirit, and
with less to go on. Build the program and add `--lean-artifact`:

```sh
hale build tests/lean/verification/tariff.hl -o tariff.bin
hale verify tests/lean/verification/tariff.hl --lean tariff --lean-derive \
    --lean-artifact tariff.bin --check-lean tariff
```

The compiler subtracts in 32-bit registers, tests the unsigned order
and selects, so the instructions share no subterm with the source to
substitute through. `Artifact.lean` works out which input bits each
side can read: a mask by a literal narrows them, a sum reaches every
bit below the highest one asked for, and a comparison reads its
operands whole. That analysis is proved, so two inputs that agree on
those bits give the same result. Here it finds the low six bits of
each argument, and the linked code and the source body are evaluated
on all 4096 values of them. `HaleWord.finite_agree` then says the
linked entry returns, on every pair of 64-bit inputs, what the model's
evaluator gives for the body. Change the bound the linked code
compares with from 23 to 22 and the proof is refused. This works on
Linux x86-64 and macOS ARM64 for a function that reads at most twelve
input bits in all.

### A table the compiler keeps

`tests/lean/verification/rate_card.hl` has a card of sixteen bands.
Each band has a base charge and a mask for the bits of a meter reading
that are added to it, packed in one word. `cardBase` and `cardMask`
take the fields apart, two claims say each refines the card as it is
listed, and `charge` uses both.

```sh
hale build tests/lean/verification/rate_card.hl -o card.bin
hale verify tests/lean/verification/rate_card.hl --lean card --lean-derive \
    --lean-artifact card.bin --check-lean card
```

The compiler does not keep sixteen comparisons. It bounds the band and
loads the word from a table it puts in the program's read-only data.
The proof reads that load: the table's bytes are in `Artifact.lean`
beside the instruction bytes, the test that bounds the index is on the
path to the load, and the loaded word is a choice among the table's
words. `pure_F` says the linked function makes no call, load or store
that anything else could see, and `refine_F` that it returns what the
source body gives on every input. Change one word of the table in
`card.bin`, or the bound the code compares the index with, and the
proof is refused.

`charge` reads six bits of the band and up to eight of the reading,
too many to try every value. Given the band, the linked code and the
source body are the same small expression, so they are compared band
by band (`HaleWord.staged_agree`). Where the compiler keeps a call to
another function of the program, the reader follows the call into
that function's code.

This rests on the reading of each instruction and on the program's
read-only data being, when it runs, the bytes the file has. It works
on Linux x86-64 and macOS ARM64, for tables of up to 64 words of
eight bytes.

## Checking coded streams

`tests/lean/verification/fixed_stream.hl` compares readers on arbitrary
finite sequences of aligned nine-bit lookaheads. Each result contains
the decoded token and the number of bits it consumes. In this stream
representation, 512 with width zero marks a reserved prefix. A second
claim passes every finite literal sequence through the encoder and both
readers, including the end marker. Establishing alignment from a raw
bitstream is a separate step.

With a linked Wasm32 module that retains `optimized` and its copy
helper, `all_prefixes` also has an entry proof. It reads the linked
loads, decisions and writes, checks all 512 cases for the low nine
bits of an arbitrary word and composes them by induction over the whole
stream. The proof includes the copier and both fields of every token.
It assumes a valid input layout, faithful symbols, enough stack and
memory and successful disjoint arena operations. The `recursive-image`
binding in `MANIFEST.json` identifies this proof. A command that prints
only the sum of widths can have its own proof even if the reader was
inlined. That command alone leaves the universal claim open at the
linked level.

When the module also retains `encode`, `read` and the required copiers,
the `literals` claim has two `composed-recursive-image` bindings. For
each input, the exact sequence produced by `encode`, including the
final zero prefix and its terminal node, is the input to each reader.
Both paths must return the specified sequence of symbols and widths,
ending in symbol 256 with width 7. The intermediate sequence must
remain live and immutable between calls. The proof covers those calls
in order under the same frame assumptions. It does not establish
how a caller selects the entries.

Suppose the binary retains `encode` and `optimized` but drops `read`.
The compiler can still check the optimized round trip for every
finite input. In `MANIFEST.json`, find the ordinal for `literals`
under `artifact.partial_groups`. Its `members` list gives the checked
path and its theorem in `Artifact.lean`. The `unbound` list identifies
the other path. The group stays in `model_only_ordinals` until both
paths have linked proofs. The same distinction applies to stored
lengths in `length_stream.hl`. A successful command on one input
cannot supply a missing path.

The score classification and award passes in
`tests/lean/verification/ranked_scores.hl` use the same reasoning.

In `tests/lean/verification/split_headers.hl`, the input is a sequence
of low and high words. The encoder takes the bottom byte of each and
writes the two length bytes and their complements. The `recovered`
and `consistent` claims check length recovery and a zero error mask
after encoding.

The separate `malformed` claim checks the reader on **every** sequence
of four aligned fields. The error mask marks each bit where LEN and
NLEN agree. For example, the high bytes 0 and 254 agree in their low
bit, so the error mask includes 256. A reader using OR in place of XOR
can pass both round trips and that example. The arbitrary-input check
also considers overlapping set bits and rejects the change.

Look for one `recursive-image` and two `composed-recursive-image`
bindings. The compiler checks the bit operations on every stored word
and follows the recursive link and the copy. The same proof checks a
full-width change mask and duplicated byte in `sensor_channels.hl`,
even though its command only prints a record count. These entry proofs
share the layout and allocation assumptions above. They start with
aligned fields and leave raw bitstream parsing separate.

`tests/lean/verification/signed_samples.hl` uses the same induction and
finite field comparison for biased sensor readings. The sign test runs
on the recovered signed value. The proof checks the complete stream,
including the recursive tail.

In `tests/lean/verification/calibrated_line.hl`, both passes receive
the same starting phase. The first adds seven to each retained reading.
The second reserves the last position before phase 15. The compiler
checks the result for every finite line and every initial phase,
including words that wrap before reaching 15.

The proof uses a fact about the value between the calls. At phase 15
the first pass produces an empty line. On any branch where the second
pass recurses, the next phase differs from 15. This justifies the
second pass on the inputs it actually receives. The package records
the number of forwarded words on both entries. The intermediate value
must remain live and immutable between the two calls, and the usual
arena, stack, memory and allocation assumptions still apply.

In `tests/lean/verification/window_reading.hl`, the call
`scan(front(xs, room), pos, room)` first copies a prefix and then reads
a position. The compiler checks that the copy uses `room`, even though
`pos` has the same type. The scalar proof follows both arguments on
every child call. It covers the signed position checks, the low twelve
bits of a reading and the −1 result for an invalid position. It assumes
the copy stays live and immutable until the query finishes. The two
entry proofs leave the caller's choice of entries open.

A decoder can also call a helper that takes only words. For instance,
`bStep(b, a, x)` computes one checksum word using two signed remainders.
If that helper survives in the Wasm module with its full argument list,
look in `artifact.word_helpers` for its `word_execution` theorem. The
result is checked for arbitrary words, including negative values. This
proof leaves open whether the linked decoder calls that helper with
the right arguments. Check `bindings` for the decoder's own proof.

In `tests/lean/verification/phase_journal.hl`, the recorder clears the
journal at phase 17. Otherwise it prepends a calibrated reading to a
retained portion of the old journal. The printed result uses only the
newest reading. The `update_execution` theorem in `artifact.state_updates`
also checks the history underneath it, including the phase passed to
`retain` and the copy of the assembled journal. It assumes a live,
immutable input and successful arena operations. The enclosing scan
still needs a separate proof of its linked calls.

A `stateful-recursive-image` binding joins these steps. In
`tests/lean/verification/sliding_window.hl`, the linked proof of
`fusedWindowLaw` starts at `streamCheckedWindow` with an empty
history, the caller's room, window and expected checksum, and checksum
words 1 and 0. On a successful copy the worker reads the old history
five times. The proof checks the distance and window on every read,
the byte added to the next history, the checksum arguments and the
byte placed before the recursive result. It also checks the terminal
statuses for unavailable history, a full output and a bad checksum.

With `--lean-derive`, the same result has a size bound. The two-pass
reference computes a checksum over another traversal. The compiler
instead finds the room check in the one-pass worker and proves that
every emitted cell consumes one available slot, for any history and
checksum registers. It then uses the proved equality of the two
results. Look for `c_14_capacity` and the `capacity` field on the
linked binding. Room counts cells as an unsigned 64-bit quantity.
An arbitrary plan can contain a literal greater than 255, so writing
the returned words into a byte buffer still needs a range check.

In `tests/lean/verification/replay_journal.hl`, the same proof path
handles a recorder that resets at phase 17 and starts with scores 6
and 5. One command prints just the newest samples. The theorem also
covers the rest of each report, including replays and the final score
comparison. In both programs the worker assumes live immutable inputs,
faithful symbols and sufficient arena and stack resources. The caller
that constructs the initial inputs needs its own proof.

For `expansion` in `tests/lean/verification/zlib.hl`, look for the
retained `stream` worker, `at` lookup and `put` update. A successful
copy reads the same distance three times. Each read must use the old
history, and the next step must receive the history with that byte
prepended. The proof checks the distance limit, missing-history and
output-full results too. The capacity bound counts emitted cells.
It puts no bound on the size of the old history. This binding starts
at the worker with an empty history and the supplied room and window.
The closed command that rejects a header is separate evidence.

In `tests/lean/verification/archive_flags.hl`, a sensor stores the low
bit of each of 16 channels and can replay an earlier sample. The first
sample prints correctly even if the stored flags are wrong. The proof
also checks the packed word, the entire copied archive and each echo.
Both direct updates take two arguments. Neither has a trim pass or a
checksum helper.

A worker can use both forms of the same update. For example, when
`unboundedReplay` in `tests/lean/verification/ring_telemetry.hl` is
compiled with the update inlined for `Record`, the proof checks the
stored byte, its link to the old history and the copy passed to the
next step. For an `Echo` that calls the update after a lookup, the
proof instead uses the execution theorem for that call. Changing the
byte mask can leave the sample digest unchanged while breaking the
universal proof. The command and source theorems remain independently
checkable.

The fixed-code literal reader in `tests/lean/verification/literal_run.hl`
starts at the first code of a block and takes one bit from each input
cell. It handles adjacent 8- and 9-bit literals without byte alignment.
The scalar reader stops at the end marker, a length code, a reserved
code or a truncated prefix. The streaming reader also enforces the
output budget. Its proof covers the exact returned bytes and status for
every tape, including malformed input. The separate capacity root counts
bytes. This reader returns the first length symbol to the caller. It
does not consume the extra length bits or a distance.

On Wasm32, a retained `scan` worker with the full signature and its
copier can carry `bounded` to the linked module. The proof starts at
`scan(xs, n, 0, 0)` for any tape and any 64-bit capacity. It follows
the partial code through all nine states and checks the complete result
and its length against `n` interpreted as unsigned. For instance, a
reserved code encountered with no room still returns the reserved-code
status. The capacity check applies when emitting a literal. The
constructor-frame assumptions above apply. The same pass checks paired counters
and flag words in `tests/lean/verification/bounded_samples.hl`.

The second claim starts with arbitrary octets, writes their 8- or
9-bit codes and a seven-bit end marker, and reads the resulting tape
back. The proof recovers every low byte in order, including the suffix
after a change in code width. It does not assume padding after the end
marker. Run the source checks with

```sh
hale verify tests/lean/verification/literal_run.hl --lean run-proof --lean-derive --check-lean run-proof
```

The third claim asks what an optimized reader returns after encoding
the input, for any output capacity. One induction proves the reader
agrees with decoding followed by limiting on every tape. Another proves
that decoding an encoded input recovers all its low bytes. Substitution
through the limit gives the exact prefix and terminal status. There is
a separate bound on the length of that prefix.

To check all three claims against the retained Wasm32 functions, run

```sh
src=tests/lean/verification/literal_run.hl
hale build "$src" --target wasm32 -o literals.wasm
hale verify "$src" --target wasm32 --lean-derive --lean linked-literals --lean-artifact literals.wasm --check-lean linked-literals
hale ingest-lean --fold-imports --package linked-literals --artifact literals.wasm -o literal-audit
```

The linked proof of `recovered` follows `encode`, then `read` starting
with both registers zero. For `boundedRecovery` the same tape goes to
`scan` with the original capacity and two zero registers. Both proofs
check the actual calls to `seven`, `eight` and `nine`, including every
intermediate copy. For instance, a build can store a constant one as
the first bit of a nine-bit code. The proof checks that the caller
passes a word from 400 through 511 on this branch. It gives no license
to replace the high bit on unrestricted inputs to `nine`.

These conclusions require the retained entries and their copiers,
a live immutable tape between stages and the same resource assumptions
as `bounded`. They leave the exported caller and writes to a physical
output buffer open. In `tests/lean/verification/faders.hl` the same
rule checks a five-tick lighting ramp followed by a sampler. Changing
the peak breaks the proof even though the console still prints the
same number of samples.

For another use of this reasoning, see
`tests/lean/verification/telemetry.hl`. Two packet formats carry
different parts of a sample range. The reader can reject malformed
payloads. The round trip must show that neither rejection is possible
for the packets the writer actually produces. A second claim uses
the same composition to check a lookup that consumes packets directly.
It ranges over every position, including positions after the last
sample. Replacing the upper
range test with a stricter one loses that guarantee.

## Checking packed fixed blocks

```sh
hale verify tests/lean/verification/fixed_block.hl --lean block --lean-derive --check-lean block
python3 scripts/check-fixed-block.py
```

The example reads one final fixed-Huffman block from octets, starting
at the header and stopping at the end marker. It reads each code most
significant bit first and each length or distance extension least
significant bit first. A match becomes one copy action per requested
byte. The distance is relative to the current output, so a later byte
can read a byte just produced by the same match.

The scalar reader expands first and then limits the output. The fused
reader checks space during expansion. The proof compares the whole
prefix and its terminal status on every action sequence, then applies
that result to the common parser on every input. It includes shortages,
invalid headers, reserved codes and unavailable history. The capacity
root concerns returned bytes. It gives no bound on the temporary
action sequence, memory use or stack depth.

The example also writes a final block of literal codes. Two more
claims check the packing operations independently. Unpacking a sequence
of octets and packing it again recovers every low byte. Packing an
arbitrary bit sequence and reading it back recovers each low bit plus
exactly the zero padding needed to reach the next byte boundary. To
check the second claim, the compiler discovers a step of eight cells.
It proves every earlier ending and then the step with an arbitrary
remaining tape.

The payload theorem decodes the writer's literals at any bit offset.
A second induction expands the resulting literal sequence independently
of any prior history. The final claim follows the actual write through
the three header bits, packing, reading, parsing and bounded expansion.
It returns precisely the low bytes up to the capacity and the same
terminal status as limiting the normalized input. Filling the last
slot exactly succeeds. A nonempty suffix produces `Full`. The capacity
theorem counts emitted bytes using the unsigned interpretation of the
room word.

The compiler uses other `refines` rows to suggest equations. Each
candidate needs its own proof on all inputs in the current package.
In particular neither a circular pair of declarations nor a verdict
on another row can serve as a premise. The proof specializes an
equation at the matched arguments and uses congruence at the identical
occurrences. The kernel checks that the adjacent endpoints agree. Search tries
up to 32 distinct pairs, 16 matching proof attempts and eight
substitutions. It follows the first verified match and stops on a
repeated expression. Search failure leaves the dependent claim open
unless the compiler finds a concrete refutation.

`tests/lean/verification/triples.hl` uses the same induction for a
logger that sends three readings per packet. Each is five bits wide,
and the idle value 31 fills missing slots. Omitting even one early
ending makes the generated case split incomplete. A further observation
prepends an arbitrary existing log. This uses the packet equation under
the second argument of a different traversal.

The shared parser has an execution projection. Changing it in both
readers can preserve their agreement. The script checks the wire format
separately against host zlib, including truncated prefixes and reserved
symbols, on native and Wasm. It asks zlib to decompress both raw and
framed Hale output for every possible padding length and checks the
big-endian Adler-32 bytes. These tests cannot prove conformance to the
standard.

### Independent scalar round trips

```sh
hale verify tests/lean/verification/scalar_roundtrip.hl --lean scalar --lean-derive --check-lean scalar
hale ingest-lean --fold-imports --package scalar -o scalar-audit
```

`rawRound` checks `scalar(encode(xs), n)`. `frameRound` checks
`baseline(compress(xs), n)`. Both compare every emitted byte and the
terminal status with the low bytes of `xs` limited by the unsigned room
word. Each has its own capacity theorem. The claims cover arbitrary
finite inputs to the literal writer, including empty inputs and exact
fits.

The scalar readers expand the whole plan before clipping the result.
These proofs use no fused reader and no claim comparing the two readers.
The raw proof reconstructs the packing, token and literal equations.
The framed proof also reconstructs the envelope and checksum equations.
Changing the initial checksum breaks just the framed result. Corrupting
the common writer can affect both. The tests also check that changing
the fused reader leaves both scalar projections intact.

### Reading a long emission in stages

In `tests/lean/verification/staged_stream.hl`, each sample produces 32
ticks. Some samples add 32 quiet ticks. The reader records the low five
bits of each tick. The reference constructs the requested trace
directly, including the pauses.

```sh
hale verify tests/lean/verification/staged_stream.hl --lean trace --lean-derive --check-lean trace
```

The compiler proves one step for the quiet interval and another for
the held sample. Each step works for an arbitrary remaining stream
whose reading is known. Induction gives the reading of the recursive
tail. The generated proof of the quiet interval supplies the suffix for
the sample step. Changing the quiet duration or swapping the stages
can invalidate the claim.

### Checking ordered prefixes

`tests/lean/verification/repeat_runs.hl` checks two ordinary readers.
One consumes the requested code widths from a dynamic header. The other
consumes the copy instructions for a back-reference. Both reject a
short prefix or a different field value and return the **entire**
remaining sequence on success.

```sh
hale verify tests/lean/verification/repeat_runs.hl --lean repeats --check-lean repeats
hale ingest-lean --fold-imports --package repeats -o repeats-audit
```

For every original suffix, the first builder must prepend exactly the
eight-bit count of widths in its instruction. The second must prepend
the low nine bits of the requested length as copies of the given
distance. These claims check the builders for arbitrary command words.
The wire decoder still has to obtain a legal command and enforce the
history limit.

Look for `theorem ordered_` in `repeats/Proofs.lean`. For each builder
it expresses the full result as `Nat.repeat` of a constructor on the
original suffix. You can use this equation with a different reader.
The copy constructor carries the same distance on every step, even
when the suffix contains a literal or an error.

To find the execution result, read the function index on the left of
the equation and look up the corresponding `run_` theorem in the same
`HaleIR.Equations` namespace. The function index can differ from the
reader's index. `Runs.projects` identifies the unique result of that
typed call. Substituting the builder equation gives the full repeated
sequence. This describes execution in the application model.

In `tests/lean/verification/ticket_batches.hl` a scanner checks the
booking number and ignores the gate. The compiler proves that the
builder issues two tickets with the same gate. Changing the gate on
just one ticket preserves the scanner's claim. The stronger builder
equation then disappears.

In `tests/lean/verification/shelf_restock.hl` the same
proof checks pairs and triples of packages with two attributes and
an arbitrary original shelf. It also verifies separate order bits for
single packages and cartons. The intervening bit can have either value.

### A buffered zlib frame

```sh
hale verify tests/lean/verification/header.hl --lean header --lean-derive --check-lean header
hale verify tests/lean/verification/dynamic_block.hl --lean dynamic --lean-derive --check-lean dynamic
hale verify tests/lean/verification/zlib.hl --lean framed --lean-derive --check-lean framed
hale ingest-lean --fold-imports --package framed -o framed-audit
```

The three programs import the same ordinary Hale library in
`tests/lean/verification/deflate`. The dynamic reader has separate
claims for code lengths, tree validation, canonical codes, lookup and
bounded expansion. The framed reader can switch between stored, fixed
and dynamic blocks within one frame. A successful nonfinal block passes
its unread bits to the next reader. Only stored blocks skip to the next
byte boundary. Joining the plans before expansion lets a copy read bytes
produced in an earlier block. The header advertises a window from
256 through 32768 bytes. Both readers reject a copy beyond the window,
even when enough bytes are available from previous blocks. The
`width` claim checks the eight sizes against a table. `carried` checks
the trailer split for arbitrary window values. `distance` compares
one copy in each reader with a separate outcome for any history and
room. A distance outside the window fails before the room check. A
valid copy with no space returns `Full` without writing a byte.

In `header.hl`, the two readers in `header` use the same remainder
test. If you change both divisors from 31 to 29, that claim still
passes. The separate `checkBits` claim catches the change. Its
reference weights the first byte by 8 because 256 leaves a remainder
of 8 modulo 31. Hale checks that the actual word operations fit
before using this identity. It compares the returned envelope on
both paths, including a missing byte and a preset dictionary.

In `zlib.hl`, `baseline` checks the full output before limiting it.
`inflate` checks the bounded expansion. The `boundedFrame` claim compares
the entire prefix and status and checks the output count against the
unsigned room for every packed input. Both use the same block parser.
An end marker with at least eight bits left before the checksum is a
trailing-data error. A preset dictionary is reported separately.
The buffered interface reserves the last four bytes before parsing the
body, even for cuts inside the trailer. A streaming host that starts
producing data before obtaining those bytes may report a different
prefix on truncated frames.

The header and trailer induction reconstructs the complete embedded
sequence and the low 32 bits of the supplied checksum. The checksum
induction covers arbitrary initial accumulator words. The final
`transferred` equation composes the physical write, split, payload
decoding, expansion, output check and checksum. It checks every byte
and whether the capacity suffices. The compiler proves all seven
substitutions again within the package. A context may use the same
intermediate in multiple fields only at identical arguments.

The writer produces one final fixed block of literal codes. The round
trip covers that writer's image. The host checks also exercise mixed
blocks, malformed continuations and overlapping copies across blocks.
Preset dictionary contents remain outside this profile. Input extraction,
target layout, resource limits and host integration remain separate.

A constructor can now hold other supported inductive values. The
projection resolves up to 32 layers in dependency order. Self-recursion
still requires descent to an immediate child. Cross-family cycles stay
open. The `parcel.hl` example checks two measurement sequences and a
calibration stamp that occurs only in a field. Replacing the stamp or
exchanging the two sequences refutes the claim.

## Checking complete recursive results

```sh
hale verify tests/lean/verification/headers.hl --lean header-proof --lean-derive --check-lean header-proof
```

Here each input item supplies a length in its low 16 bits. The reference
produces four bytes per item, in order. The implementation splits a
packed word. The claims compare all four bytes in every group, recover
the low 16 bits of every input, and check that every writer discrepancy
is zero. This is an arbitrary finite sequence of aligned fields. It
leaves framing, truncated byte streams and storage capacity open.

The checker unfolds the composition in `roundtrip` and discovers the
induction hypothesis for its tail. A separate, checked word equality
justifies each payload comparison. Dropping the tail breaks the
recovery law even when the first length is correct. The constructor
and its arguments are observable, so replacing a terminal error with
an ordinary end also changes the result.

In `tests/lean/verification/length_stream.hl`, the readers receive
individual bytes. A reader can finish between fields, run out of bytes
partway through a field, or reject a bad complement. Both readers
preserve the same prefix and report the same terminal result. The
checker discovers that the phase and three pending bytes agree between
the readers, then checks their updates at recursive calls. It also
checks that each reader recovers the original low 16 bits from every
encoded sequence. These checks cover the length fields alone. They
leave block framing, payload processing and buffer capacity open.

In a Wasm32 build retaining `packed` and the output copier, the linked
proof of `same_errors` starts at `packed(xs, 0, 0, 0, 0)`. This is the
entire definition of `compact`. The manifest gives the worker's symbol
and those four words under `initialized-recursive-image`. The proof
covers every finite input, including arbitrary high bits, incomplete
fields and a corrupt complement after any valid prefix. It uses the
same layout, allocation and resource assumptions as the fixed-prefix
reader. It does not prove that a caller supplied the initial state.

A separate `roundtrip` proof requires the encoder, both reader workers
and their copiers. The encoder writes four output records for every
input word. The proof follows each pointer to verify the low byte,
high byte and their complements. Each reader starts at its declared
initial state on this exact sequence. Both must recover the low 16
bits in order and finish at the end of the sequence. A build that
drops either reader cannot earn this group result.

The same rule in `tests/lean/verification/roster.hl` starts at a
different state and carries the first member of each team. In
`tests/lean/verification/trios.hl` each registration generates three
consecutive IDs before the reader selects a leader. Changing only the
third ID leaves the leaders and count intact but fails verification of
the registration step.

The change counter in `tests/lean/verification/samples.hl`
uses the same reasoning with a previous value and a running count.

The stored-block example adds a zlib header, payload processing and a
four-byte Adler-32 trailer. Its four claims check checksum
rejection, a complete round trip, bounded decoding of arbitrary input
and the result of bounded decoding after encoding. Each comparison
includes the terminal status. The compiler discovers that the
two running sums must agree at a block boundary. For the damaged stream
it proves the final comparison fails by identifying an inverted bit.
The register tape in `tests/lean/verification/readouts.hl`
uses the same discovery with three shared arguments and a different bit.

```sh
hale verify tests/lean/verification/stored.hl --lean stored --lean-derive --check-lean stored
python3 scripts/check-stored-stream.py
```

The script tests the emitted octets against the host zlib on native and
Wasm, including a checksum wrap and a block with a nonzero high length
byte. These are interoperability tests. The proofs quantify over every
finite payload in the constructor model. They leave fixed and dynamic
Huffman coding, allocation and target execution open.

The bounded reader in the same example accepts an output capacity
as its second argument. The reference limits the result after decoding.
The streaming version checks space before emitting each byte, so it
can stop early. Both must return the same prefix and status on **every**
input, including malformed or incomplete streams. A failure before the
next payload byte takes precedence over a full buffer. The final checksum
is still checked when the last payload byte uses the last slot.

The generated `c_2_capacity` also proves that neither result contains
more elements than the unsigned slot count. A slot holds one byte here.
The measurement log in `tests/lean/verification/measurements.hl`
instead counts emitted readings and skips resets. A shared mistake in
the two implementations can leave equality intact while losing this
independent length bound.

The following commands check the bounded reader in the linked Wasm32 module.

```sh
src=tests/lean/verification/stored.hl
hale build "$src" --lean-derive --target wasm32 -o stored.wasm
hale verify "$src" --target wasm32 --lean-derive --lean linked-stored --lean-artifact stored.wasm --check-lean linked-stored
hale ingest-lean --fold-imports --package linked-stored --artifact stored.wasm -o linked-stored-audit
```

For `bounded`, the compiler checks `stream(xs, 0, 0, 0, 1, 0, room)`
with arbitrary input and capacity. It follows all 13 reader phases,
including the header check, stored lengths and complements, both
running sums, trailer and end of input. A late checksum error retains
the entire decoded prefix. The length bound uses the same returned
list. The encoder, round trip and deliberately corrupted writer remain
model results in this build.

This entry proof assumes valid Wasm32, faithful private symbols,
well-formed immutable input, a live parent arena, fresh aligned
disjoint allocations, noninterfering arena operations and sufficient
memory and stack. It leaves the exported call path and physical
output storage open. The unrelated `cycle_offsets.hl` program checks
a signed remainder after a change of control state.

### A caller-owned byte buffer

Open `c_2_capacity_buffer` in `stored/Proofs.lean`. It combines
`c_2_capacity` with the typed call executions and their agreement.
The same projection applies to other bounded results with one recursive
constructor containing exactly one word and one tail in either order.
It preserves each terminal constructor with all its fields. An extra
payload or a choice of recursive tags leaves the original length and
equality proofs intact.

```sh
hale ingest-lean --fold-imports --package stored -o stored-audit
hale verify stored-audit/main.hl
```

The optional `sequence_bounds[].byte_output` record names the actual
capacity theorem and lists the conditions for this model result.
Ingestion checks the compiled theorem, including the calls and the
bound supplied to the adapter, before grouping imports. The evidence
appears at `package.claim_rows[].sequence_bound.byte_output` in
`coverage.json`. It adds no linked claim.

`HaleIR.Structural.Output.publish` specifies a checked adapter. It
takes an arbitrary initial `HaleMemory.Bytes` heap, address width,
caller span and byte offset. The span must fit the address space. The
first address and the unsigned room count must be representable, and
the **entire** advertised room must fit at that offset. The caller
also needs `Exact`, meaning each emitted word fits one byte. This
condition matters for general logs where a reading might be 256.
Invalid requests have no update. There is no implicit narrowing or
shortening.

### Proving that the output words fit

```sh
hale verify tests/lean/verification/ledger_bytes.hl --lean ledger --lean-derive --check-lean ledger
hale ingest-lean --fold-imports --package ledger -o ledger-audit
hale verify ledger-audit/main.hl
```

In this example `record` skips some events and emits `(x ^ key) & 255`
for each signal. `bound` clips the output to the available room. The
compiler proves that `record` produces bytes and that `bound` preserves
this property. The terminal code 8193 survives as metadata. Only the
emitted signals occupy bytes.

Open `c_0_capacity_arg2_bytes` in `ledger/Proofs.lean`. It covers the
reference and both implementations for every finite input, key and
unsigned room count. Its `Ready` result supplies the `Exact` proof to
`Ready.write`. The caller still supplies a fitting destination. The
`word_fit` field next to `byte_output` names the additional theorem.

Changing all three masks to 511 preserves the equality and capacity
proofs. The input can now produce 506, so the conditional
`c_0_capacity_arg2_buffer` remains and `word_fit` is absent. Plain
`--lean` also keeps the conditional contract without running the range
search. In `zlib.hl` the stronger theorem is `c_9_capacity_bytes` for
the writer and reader round trip.

A reader can also return an error code outside the byte range.
In `history.hl` the compiler proves that `load(h, d)` returns a byte
or 256. The check for 256 stops the copy on error. The success path
can therefore emit that same lookup. Checking `load(h, d + 1)` would
leave the byte proof open. In `sensor_readings.hl`, the compiler
uses a reversed comparison, `4097 != bucket(x, bias)`, even inside
a nested saturation check. Both examples retain their terminal status
when a reading fails.

A compiler-generated predicate can also carry this guarantee across
intermediate data types. To inspect the input conditions on expansion
and the corresponding proof for a producer, run

```sh
hale verify tests/lean/verification/plan_ranges.hl --lean plans --lean-derive --check-lean plans
```

In `plans/Proofs.lean`, find `HaleIR.Equations0.conditionalReady`.
The selected fields require each literal to fit a byte and each tail to
satisfy the same predicate. A copy distance is a full word. The program
still reports invalid distances, even when the output is full. A caller
can also pass an unmasked literal of 511, so this theorem requires the
input predicate and gives no `word_fit` entry. During package ingestion,
Hale checks each reported range theorem against the compiled reference
and capacity argument. Giving this conditional theorem a different name
cannot discharge the input predicate.

The third claim starts from raw instructions. The ordinary producer
masks literals and preserves the tail condition through its copy
builders. Its `c_2_capacity_bytes` theorem therefore applies to all
instruction sequences. It leaves address fit, ownership and backend
execution to the caller. In `mail_ranges.hl` the same search tracks a
sample inside a message, skips the message ID and keeps the terminal
status intact. A separate header word induces its own visible premise
on the last claim.

For a parser that builds a literal one bit at a time, inspect the
generated `region_` declarations in these packages.

```sh
hale verify tests/lean/verification/fixed_block.hl --lean fixed --lean-derive --check-lean fixed
hale verify tests/lean/verification/stored_ranges.hl --lean stored --lean-derive --check-lean stored
hale verify tests/lean/verification/packed_fields.hl --lean packed --lean-derive --check-lean packed
```

Each row describes the word values allowed at one counter value.
For the fixed reader, the seven-bit prefix is at least 24. Adding a
bit therefore gives at least 48, so the first literal subtraction
cannot underflow. The longer form reaches a prefix between 200 and
255 before its final bit. In the stored reader, after seven bits the
accumulator is at most 127 and the next weight is 128. These proofs
supply `c_0_capacity_bytes` for the fixed reader and
`c_1_capacity_bytes` for the stored reader, for arbitrary wire inputs.

The two bounded readers in `stored_ranges.hl` share their length
check. Change the shift on the final length bit from 15 to 14 and
both can still agree on the wrong answer. The separate `complement`
claim checks the last step against two independently extracted
16-bit fields. Hale proves that the last bit and the other 15 bits
do not overlap, then checks the complement relation. The claim
preserves rejection, the exact unread tape after an empty block and
the payload count for a nonempty block. It assumes the supplied
31-bit accumulator and reuses the payload reader. Plain verification
leaves both independent length claims open and keeps the two earlier
comparisons.

The `complete` claim starts earlier, at the first length byte. For
zero through three available bytes it checks `Short`. For any four
bytes and tail, Hale proves that the bit-by-bit reader accumulates
the same fields as the byte reader. Changing the weights of the first
31 bits can break this proof while preserving the final transition.
For nonempty blocks the reference then reads one byte per step.
The `bytes` proof shows that eight bit steps emit the low byte of
the same word and reach the same next state. It includes an early
end and the exact suffix when the count reaches one. A zero count
on entry starts the length phase. In that case the byte reader
consumes the first length byte and shares the following continuation.
The four-byte specification handles an empty block separately.

Try changing the decrement in `counted` from one to two. `bytes`,
`complete` and `dispatched` lose their proofs. The original decoder's
byte bound still holds. Change the decoder's own weight update from
doubling to tripling and it loses that bound too.

The `dispatched` claim goes back one more byte. Give the dispatcher
any nonfinal stored header at an octet boundary. Its three low bits
are zero and the five padding bits can take any values. Hale checks
the header bits and the alignment of the remaining octets, proves
that the dispatcher skips the five bits and then reuses `complete`.
The resulting plan must equal the byte reader's plan. Change the
skip counter and `padding` and `dispatched` fail while `complete`
still holds. Swap the two complement bytes in the reference and
`complete` and `dispatched` fail while `padding` still holds.

The `flagRead` claim also covers headers that start partway through
a byte. The eight functions in `starts` call the same dispatcher with
zero through seven arbitrary padding bits after the header. The low
bit of `tag` selects whether this is the final block. Three rounds
of proof reuse connect all eight calls to `independent`, which reads
whole bytes and uses `ending` to interpret the final flag.

Try changing the condition in `endBody` to `last == 1`. The `flagPolicy`
claim finds a counterexample even though `flagAlign` still compares two
calls with the same faulty helper. The independent comparison cannot
use that helper until the policy checks again. The final padding scan
is shared. Its separate `finalTail` claim rejects an extra octet and
accepts an empty suffix. These checks begin with a complete three-bit
stored header. They do not establish how a preceding compressed block
reached that position.

The dispatcher can choose between stored, fixed and dynamic blocks,
or report the reserved type. Run

```sh
hale verify tests/lean/verification/block_choices.hl --lean choices --lean-derive --check-lean choices
hale verify tests/lean/verification/report_policy.hl --lean reports --lean-derive --check-lean reports
```

In `block_choices.hl`, `reader` feeds the three low bits of a word to
the actual dispatcher. The specification classifies the type with
one mask. The remaining tape is arbitrary. The proof checks the
selected reader, its starting arguments, final flag and exact suffix.
Both sides call the same payload readers. Independent claims check
all shorter headers and distinguish up to seven final padding bits
from a trailing byte. Ordinary verification checks both of those
claims without the extra search.

With `--lean-derive`, the compiler can compare two conditional
results before splitting the input tape into cases. It collects the
bit positions read from a word, then tries the smallest low-bit
window containing them. Replay checks the masked observations
against the original operations over all 64 bits. Every value in
the window must select equal results, including arguments passed to
recursive functions. In `report_policy.hl`, the two settings use bits
zero and two. The window includes bit one, even though changing that
bit alone leaves the report unchanged.

Final blocks must apply the end policy after all the literal and
copy actions. To compare an inline check with a separate pass, run

```sh
hale verify tests/lean/verification/fixed_end.hl --lean final-block --lean-derive --check-lean final-block
hale verify tests/lean/verification/labels.hl --lean labels --lean-derive --check-lean labels
```

For every input tape and every setting of the fixed reader's five
state words, the two calls in `fixed_end.hl` produce identical plans.
They share the symbol decoder. One checks padding at the end symbol.
The other returns the exact unread tape there and checks it after
parsing. This compares every literal, copy distance and failure, even
if output later stops at a capacity limit. It establishes where the
end check can run. It does not establish the code table itself.

Expanding a chain of conditional builders can duplicate the tail many
times. With `--lean-derive`, the compiler can prove once for each builder
that a traversal preserves its prefix and continues at the tail. The
constructor case must retain the payload and every parameter passed to
the recursive call. Neither a test nor a payload may inspect the tail.
Lean rechecks these equations in dependency order before the induction
on the input. In `labels.hl` the tail is the first argument. The same
rule checks that printing a batch number immediately or adding it in a
second pass preserves every selected destination and tear line.

To check the transition between blocks, run

```sh
hale verify tests/lean/verification/block_sequence.hl --lean blocks --lean-derive --check-lean blocks
hale verify tests/lean/verification/print_queue.hl --lean queue --lean-derive --check-lean queue
```

The first comparison follows the actual loop. Its reference appends
a list of actions when the current block reaches a successful boundary.
It preserves earlier errors. Both traversals use the same single-block
parser and suffix extractor. Try changing the extractor to return an
empty tape at every boundary. Both traversals still agree, but the
separate `cursor` claim loses its proof. That claim checks the returned
plan against continuing directly on the tape stored in the boundary.

Two loops given the same allowance can both stop early. To check
that the decoder starts with enough iterations, run

```sh
hale verify tests/lean/verification/block_budget.hl --lean budget --lean-derive --check-lean budget
hale verify tests/lean/verification/trace_budget.hl --lean runs --lean-derive --check-lean runs
```

In `block_budget.hl`, the decoder gets one iteration per input bit.
The reference extends that allowance by an arbitrary tape. They
return the same action plan on all byte inputs, including malformed
ones. The compiler proves that each recursive call has strictly
less unread input. It counts only input links, so a long sequence
of copy actions can still carry a short unread suffix. The proof
checks both branches of every helper that can carry that suffix.

The second example counts runs of equal readings. Its cursor can
skip several readings in one step. Returning the original cursor
can make the result depend on how many iterations remain. The
comparison then loses its proof.

The print queue uses the block sequence rule with different input
and output types. Each job supplies a stop flag and a report that can
include pages or a jam. The compiler proves how a report combines
with the remaining pages, then applies that equation inside the job
case. Changing only the stop flag breaks the queue comparison while
keeping the report equation.

The same reasoning applies to the receiver in
`tests/lean/verification/channel_pairs.hl`. Each sample feeds two
channels. The receiver strips a marker when an odd number of words
arrives. Even though the claim about the received data appears first,
Hale discovers that the samples contribute an even count, then uses
that fact inside the receiver's parity calculation. Plain verification
proves the count. Pass `--lean-derive` to check all three claims. The
third reuses the receiver comparison under a conditional consumer.
Changing the marker passed to that consumer loses only the third
proof.

In `tests/lean/verification/playback.hl`, each reading occupies ten
ticks. Mode 23 mutes them without shortening playback. The filter
checks the same mode at every tick. The compiler splits on the mode
once per reading and checks both cases. It reuses the resulting
equation when a separate function reads the mode from the stream.

For a smaller example, run
`hale verify tests/lean/verification/category_rows.hl --lean rows --lean-derive --check-lean rows`.
The filter reconstructs a three-bit category with weights 1, 2 and 4.
Its specification masks the row identifier once and shifts it right.
The proof preserves every selected identifier in order.

In `tests/lean/verification/ticket_marks.hl` the same reasoning filters
an arbitrary list of bookings. It checks the even-numbered bits of the
gate against the complementary bits of each booking. A collision
between the two gate masks can produce a carry and loses the proof.

The compiler must also prove how the parser enters and resets the
counter and where the one-bit inputs come from. `packed_fields.hl`
uses different argument and field orders to pack six low bits at a
time. Changing its initial accumulator to 256 in both implementations
keeps the comparison valid but leaves the byte guarantee open.

A signed test such as `code < 256` also accepts negative codes. The
compiler follows the lower bound through the lookup and the table
builder. To inspect this proof in two domains, run

```sh
hale verify tests/lean/verification/indexed_codes.hl --lean directory --lean-derive --check-lean directory
hale verify tests/lean/verification/dynamic_block.hl --lean dynamic --lean-derive --check-lean dynamic
hale verify tests/lean/verification/decoder.hl --lean decoder --lean-derive --check-lean decoder
```

The directory example preserves positions while skipping unused
names. A supplied directory can contain position −2, so the first
claim retains an input condition. The second claim starts its index
at zero and bounds the number of names first. Its generated proof
keeps the position plus the remaining length at most 2^63. Look for
`Index.current` and `Index.advance` in `directory/Proofs.lean`.

The dynamic reader uses the same argument for a literal alphabet.
Its limit comes from the actual header field `257 + (s & 31)`.
The mixed reader also needs the unread suffix to contain only bits
when it starts the next block. In the decoder package, the scalar and
streamed comparisons against `frameSpec` have `c_0_capacity_bytes` and
`c_1_capacity_bytes`. The `zlib.hl` reader has `c_8_capacity_bytes`
on arbitrary wire inputs, independently of the writer round trip.

A fault shared by both readers can escape their comparison. In
`decoder.hl`, change the first-byte test in the imported `at` from
`d == 1` to `d == 2`. The frame comparisons still hold. The
`indexing` and `historyRead` claims have counterexamples because they
use a separate zero-based definition. Changing only the distance mask
from 32767 to 32766 leaves `indexing` proved and `historyRead` open.
The history proof covers the word and sequence operations, assuming
the supplied history and distance. It gives no physical address or
allocation guarantee.

For a different use of the same rules, run

```sh
hale verify tests/lean/verification/price_band.hl --lean prices --lean-derive --check-lean prices
```

This example compares a masked selection with a direct price range
and checks a second range on the size of the order. The price, waiver
and order size have independent values. Changing just the count bound
leaves the price filter proved.

For valid requests, `Written` gives the exact output span, nonwrapping
address of every slot and byte contents in order. Reading back those
bytes with the returned count and terminal recovers the complete
reference result. Even a late checksum error returns its prefix. Every
other byte retains its initial value, including unused room. A write
to a disjoint span commutes with the output update.

The backend must establish the input mapping, live writable ownership,
separation from live inputs and any concurrent writers, and that the
actual stores, count and status implement this adapter. The theorem
supplies a memory contract. Allocation, temporary storage and linked
execution remain separate obligations.

### Reusing checked equalities

`tests/lean/verification/packet_formats.hl` has two readers for the
same stream. Each reader packs a different number of samples at a
time. An existing proof for each reader gives its exact result on
every input. The first two claims ask whether the readers agree and
whether appending either result to the same history agrees.

```sh
hale verify tests/lean/verification/packet_formats.hl --lean packets --lean-derive --check-lean packets
```

With `--lean-derive`, the compiler can use equalities proved in a
previous round. First it reverses one reader's equation and chains
it with the other. Then it substitutes the result in one argument of
the history operation, keeping the previous history fixed. Reordering
the claims gives the same rounds. Changing the history invalidates the
last substitution. Inspect `structural_projections[].closure` in the
manifest and the equation proofs in `Proofs.lean`.

The search uses resolved function identities and typed terms from the
selected application model. It checks both sides of each substitution
and reconstructs the independent proofs at the leaves. A cycle has no
starting fact. Only unconditional equations for complete structural
results enter this adapter. Matching declared properties alone says
nothing about equality of results, effects or failures. The procedure
is bounded, so an open claim can remain open even when it is true.

An equation assembled by substitution can start another proof. In
`tests/lean/verification/scalar_agreement.hl`, the compiler first
reconstructs both scalar round trips through the packing and payload
equations. For framed input it also checks the wrapper and checksum.
Reversing one result and chaining the two gives equality of the returned
prefix and status for every input and capacity. Applying the same status
reader gives the second comparison. These laws concern the decoders on
their respective writers' outputs. They leave the raw and wrapped wire
bytes distinct.

```sh
hale verify tests/lean/verification/scalar_agreement.hl --lean agreement --lean-derive --check-lean agreement
hale ingest-lean --fold-imports --package agreement -o agreement-audit
```

`tests/lean/verification/label_printers.hl` applies the same argument to
two printers. Both append high nibbles to a previous sequence and price
the result. The previous sequence and rate must agree. The compiler
preserves the exact operation in the rate expression, so a change from
masking the rate to setting those bits invalidates the comparison.

When an intermediate bridge equation is omitted from `claims`,
`--lean-derive` decomposes the remaining open comparison backward into
typed intermediate equations and discharges them from the independently
checked leaves. `tests/lean/verification/ledger_stages.hl` and
`tests/lean/verification/sensor_pipeline.hl` exercise multi-hop chains,
nested and multi-argument congruence, constructor and word contexts,
non-variable substitutions and right-hand peeling without explicit
bridge claims in the source.

Use `hale run --lean-derive FILE` or `hale build --lean-derive FILE`
when a required claim needs this search. These forms request discovery
during checking and leave the generated program unchanged. Put the
flag before the file for `run`. Arguments following the file belong
to the program. Without the flag, unresolved `refines` requirements
still block execution.

## Checking overlapping copies

In `tests/lean/verification/history.hl`, copying three bytes at a distance
of two from the history `AB` produces `ABA`. The third read uses the
first byte emitted by this same copy. With only two available slots the
result is `AB` followed by `Full`. A missing source byte or a distance
outside 1 through 32768 gives `BadDistance`.

The reference expands the match and then limits the result. The fused
copy stops early. The proof compares the entire prefix and the final
status for every history and requested span. The capacity argument
has zero-based index 2, so its separate root is `c_0_capacity_arg2`.
This standalone operation assumes a parsed match and a 32 KiB window.

The Wasm32 proof starts at the retained `copy(n, h, room, d)` and
checks the separate lookup `at(h, d)`. Both arguments `n` and `h` can be
arbitrary finite lists. The two words `room` and `d` can have any bit
pattern. The linked proof checks that the lookup uses the distance,
and that the next history begins with the emitted byte and points
back to the current history. If both the distance and the remaining
capacity are zero, the result of a requested copy is `BadDistance`.
An empty request still returns `Done`.

```sh
src=tests/lean/verification/history.hl
hale build "$src" --target wasm32 -o history.wasm
hale verify "$src" --target wasm32 --lean-derive --lean linked-copy --lean-artifact history.wasm --check-lean linked-copy
hale ingest-lean --fold-imports --package linked-copy --artifact history.wasm -o copy-audit
```

As with the literal reader, this requires well-formed immutable inputs,
a live parent arena, successful noninterfering allocation and sufficient
resources. The proof concerns the returned list and its length. The
caller, a concrete output buffer and the parser supplying the match
need separate evidence.

In `tests/lean/verification/feedback.hl` a mixer records an adjusted
level while displaying the low three bits of a previous level. The
same rule has to check both values. Changing just the adjustment
changes a later frame and fails verification even when the printed
first levels agree.

To drop the fixed 32 KiB history assumption, replace the two-pass
Adler-32 inspection with a single-pass online decoder, check the RFC
1951 §3.2.5 code tables against explicit specifications and packed
single-word lookups, and extend compressor round trips to multi-distance
periodic overlapping matches (`length > distance` at `distance >= 2`,
including extra length and distance bits), run

```sh
hale verify tests/lean/verification/rfc_tables.hl --lean tables --lean-derive --check-lean tables
hale verify tests/lean/verification/sliding_window.hl --lean window --lean-derive --check-lean window
hale verify tests/lean/verification/overlap_codec.hl --lean overlap --lean-derive --check-lean overlap
```

In `sliding_window.hl`, `windowCap` proves `c_0_capacity` and
`c_0_capacity_bytes` (`word_fit`) on the retained `window`-bounded slice,
`trimLaw` and `loadLaw` prove push-and-trim retention and in-window
lookup agreement against unbounded history across all negotiated CINFO
windows (`256..=32768`), `boundedCopyRun` proves direct overlapping
copy-run execution with bounded history, and `singlePassFrame` proves
the single-pass online Adler-32 + bounded-window frame decoder
`inflateSinglePass` equivalent to `frameSpec` over arbitrary wire inputs
(including malformed headers, block trees, distances, trailers and exact
`Distance > Full > Checksum` precedence) with `c_19_capacity_bytes`. In
`overlap_codec.hl`, `compactOverlap` coalesces both distance-one repeats
and distance-two periodic self-overlapping runs (`ABABAB`) and round-trips
through both `baseline` and `inflateSinglePass` to `observed(xs, n)` with
`c_19_capacity_bytes`. For unrelated uses of the same multi-helper fold,
signed-offset interval and multi-stage rules, see
`tests/lean/verification/ring_telemetry.hl` and
`tests/lean/verification/packet_bursts.hl`.

Two different limits apply in the sliding-window example.
`c_14_capacity` counts the output cells against the caller's room.
The call invariant in `c_14_projection` counts the retained history
against the window. With an empty window the update resets the
history. Otherwise the trim step must leave room for the new head.
Look for `historySpan_` in the projection and `reserve_` in its
supporting proofs in `Proofs.lean`. `c_1_capacity` also bounds the
result of `trimLaw` on arbitrary histories. These counts do not
guarantee that an unmasked word fits in one byte or that allocations
succeed.

These are theorems about the source. To check a linked file as well,
give `main` one input and print one word, then build the file and verify
it with `--lean-artifact`. For `rfc_tables.hl` the linked table entries
are proved for every code. For a decoder, Lean follows the file on the
frame in `main`, so a truncated frame or a wrong checksum is checked
only if `main` contains one. `spec/dynamic-deflate.md` lists the frames
that the tests follow.

The same rule checks `tests/lean/verification/playlist.hl`. Its two
independent inputs are a stream of actions and an album. Pausing keeps
the next track in place. Advancing on pause gives a concrete failing
request sequence and album.

## Checking the result and effects of the same function

`tests/lean/verification/ordinary.hl` checks six properties of an ordinary function.
They cover arithmetic, an effect restriction, a named predicate,
control and address traces, and an explicit cost bound.

```text
fn quote(x: Int) -> Int { return x + x; }
fn doubled_law(x: Int, y: Int) -> Bool { return y - x == x; }
group quotes = { quote };
main locus Pricing {
    claims {
        doubled: require ensures(all quotes, result == x * 2);
        relational: require ensures(all quotes, forall(k, implies(x == k, result == old(x) + k)));
        offline: forbid reaches(quotes, effects(syscall));
        named: require theorem(all quotes, doubled_law);
        uniform: require constant_time(all quotes, x);
        quick: require deadline(all quotes, 500 ns, cost(2, 10));
    }
}
fn main() { Pricing { }; }
```

Use the same source on a native ARM64 or x86-64 host and on Wasm.

```sh
src=tests/lean/verification/ordinary.hl
hale build "$src" -o pricing
hale verify "$src" --lean native.lean --lean-artifact pricing --check-lean native.lean
hale build "$src" --target wasm32 -o pricing.wasm
hale verify "$src" --target wasm32 --lean wasm.lean --lean-derive --lean-artifact pricing.wasm --check-lean wasm.lean
```

The commands above create no sidecar. In `MANIFEST.json`, look under
`build` for `source` set to `artifact`. On Linux, check the compiler
banners and linker lines from ELF `.comment`. LLD usually leaves its
version there. A missing line leaves the linker unknown. Wasm can
list tools in `producers`, and Mach-O can list them in
`LC_BUILD_VERSION`. Unavailable settings such as CPU and LTO are null.

For more detail, run `hale build --build-record "$src" -o pricing`
and keep `pricing.build.json` beside the executable. It includes the
target CPU, triple, LTO mode, tool versions and output SHA-256.
Verification uses `source` set to `sidecar` when the digest matches.
A missing, malformed or stale record falls back to the artifact.
Lean refusals show the record so you can compare builds. The record
supplies no proof evidence.

For each target, `c_0_bytes` in `Artifact.lean` states that all 64-bit
inputs return twice their value with wrapping arithmetic. `c_1_bytes`
exhibits the decoded return and proves the quantified contract. `c_2_bytes`
checks isolation on that same entry. The verifier rejects an identity
function substituted for `quote` even though it makes no host calls.
`--lean-derive` additionally proves the graph claim over executions.

`c_3_bytes` applies the Boolean Hale specification to the decoded result.
`c_4_bytes` compares instruction paths and data addresses for every
pair of inputs with the same public state. This observation excludes
hardware timing variation. `c_5_bytes` checks the linked instruction
count, assuming each instruction takes at most 2 ns and the scheduler
adds at most 10 ns overall. These numbers illustrate how to specify
a model. You need independent evidence for them on your target.

`tests/lean/verification/paired.hl` checks two private functions in one file.
`erase` subtracts the secret from itself and `zero` returns a constant.
The first law compares two calls to the linked `erase` with independent
inputs. The second compares linked `erase` with linked `zero` for the
same input. Both decodes must agree with their source functions.

`tests/lean/verification/invoice.hl` checks `quantity * rate + fee` for
all triples of wrapping integers. Its `main` function prints the result.
The resulting host call is outside the function under the isolation
claim. The separate `redact` function uses a local binding and a helper.
It shows how
`noninterference` varies one argument while keeping the others fixed.
Lean checks that the actual machine arguments appear in the right order.
The example also uses `require step_bound(all invoices, 64)`.
`c_5_bytes` proves this bound including startup. `c_5_cost` derives the
corresponding cost formula for any per-step and scheduling bounds.
Neither requires the example's separate `deadline` claim.

Hale retains the claimed functions at their normal calling convention.
On a private call the caller arena comes first. The register fragment
supports five `Int` arguments on x86-64 and seven on ARM64. Wasm uses
an `i32` arena followed by up to 32 `i64` arguments. `invoke_F` checks
the physical call under a live arena premise. An optimized helper can
be inlined into the checked instructions. If a direct call remains on
Wasm, Lean follows its arguments into a fresh set of locals and puts
the returned word back on the caller's stack. The step count includes
the callee. Both bodies have to decode in full. A private word
calculation can also branch. Lean checks both paths, including any
caller that resumes after a return. The resulting value proof supplies
no fixed instruction count or constant-time guarantee. For scratch regions
Lean also checks that the handle passed to the release routine is the
one returned by the creation call, even when it travels through a local.

Use ordinary `@export` for a public callback. On Wasm the checker
follows the export and any constructor wrapper, assuming a successful
`_hale_start`. A native callback has no linked proof. A claim over one
stays with its model theorem, and the manifest lists it under
`coverage.model_only_ordinals`. The other claims in the program are
still checked. Each eligible private enclosing caller receives its own
refinement theorem.

A function with a counted loop does its arithmetic in a scratch
subregion: the linked code opens one, computes, and releases it. On
Linux x86-64 and macOS ARM64 the checker follows such a function one
instruction at a time and proves `scratch_F`: every run makes exactly
those two calls, the release is of the subregion the first call
returned, and the returned word depends on the arguments alone. Under
the subregion contract that means the subregion is gone when the
function returns. A function that does anything else between the two
calls is not followed, and a claim over it stays with its model
theorem, as it does on the other native targets.

In `tests/lean/verification/relay.hl`, the eight-argument caller exceeds
both native limits. Its own claim and a group claim covering both
functions keep only their model proofs. The callee still gets its own
linked proof, and the manifest records the unchecked call. Wasm can
bind all three claims.

Native entries need an unstripped
linked file. Hale trusts the object reader for symbol resolution and
assumes the loader preserves the executable bytes. Lean checks the decoded
instruction fragment and arithmetic. The manifest names the target, file
digest and the exact ordinals bound to the entry. See the specification
for supported instructions and the assumptions on Wasm initialization.

## Following a string through an inlined call

The ordinary function in `tests/lean/verification/normalize.hl`
returns `std::str::lower(std::str::trim(input))`. Its group must avoid
the HTTP module and the `secret_use` effect. Build it and check both
claims against the same image.

```sh
src=tests/lean/verification/normalize.hl
hale build "$src" -o normalize
hale verify "$src" --lean-derive --lean text.lean --lean-artifact normalize --check-lean text.lean
hale build "$src" --target wasm32 -o normalize.wasm
hale verify "$src" --target wasm32 --lean-derive --lean wasm-text.lean --lean-artifact normalize.wasm --check-lean wasm-text.lean
```

The two `_bytes` theorems check the private function. Both prohibitions
apply to `normalize` itself as well as to `trim` and `lower`. Try changing
the declaration to `group network = { normalize };` in a copy. Running
`hale verify` on that copy reports `normalize` alone as the witness
against `offline`, before following any call.

Each primitive is a real call in the expanded application model.
Lean checks the order of calls and the arguments, including the copy
back to the caller's arena before the temporary arena goes away. Under
the contracts for these runtime calls the result agrees for every
NUL-free input.

In `main` the optimizer inlines both calls. `command_checked` checks
the original bytes of `"  TEST  "`, both operations, the pointer passed
to `puts`, the resulting `test` line and the exit code. Changing the
source to `"  test  "` and checking the original binary will fail even
though the output is identical. The case transformation is ASCII only.
The implementation of each runtime primitive remains a trust assumption.

## Checking state changes in an application

The scoreboard example keeps a high score and adds points for three
rounds. Its claims cover the initial high score, monotonic updates,
the loop result and the maximum function. No proof file is needed.

```sh
src=tests/lean/verification/scoreboard.hl
hale build "$src" -o scores
hale verify "$src" --lean native.lean --lean-derive --lean-artifact scores --check-lean native.lean
hale build "$src" --target wasm32 -o scores.wasm
hale verify "$src" --target wasm32 --lean wasm.lean --lean-derive --lean-artifact scores.wasm --check-lean wasm.lean
```

Open `MANIFEST.json`. The `record` method writes the high score and then
copies it into another field. The decoder checks the final values even
when the backend combines the stores. The invariant ranges over all
sequences of completed calls from the modeled initial states. The
receiver must be live, adequately sized and exclusively held. The
runtime checks cover the caller arena setter and the matching creation
and release calls around the unrolled loop. On ARM64 the setter check
also rejects a pair save that reaches into the caller’s frame, even if
the setter restores the stack pointer. These checks assume successful
allocation and the declared runtime contracts.

Read `artifact.coverage.call_sites` to see which callers were checked.
For `larger`, look for the refinements of `best` and the methods that
use it. A null `enclosing_theorem` leaves the caller open. Check
`model_only_ordinals` for claims without target evidence and
`not_emitted` for claims without a model theorem.

In this example `main` has its own proof. Look for `command_checked` in
`Artifact.lean`. The source predicts a signed print of `13`, fields
`[7, 13]`, six method calls and exit code zero. Lean checks those
observations against the linked command, including inlined arithmetic,
the argument handed to `printf` and the calls that release the receivers.
Changing only the arguments in `main` can invalidate this proof even
if every individual function still satisfies its claims.

On ARM64, a portable build can use an acquire load to check whether
work remains at shutdown. The command proof requires a known, aligned
word and assumes no concurrent worker changes it. Replay also checks
the 32-bit move that sets the exit code on these builds.

For a signed Wasm command, `command_prints` gives the printed line
and normal exit in the shared `HaleIR.PrintsWord` relation. The host
must format the signed argument in decimal, append one newline and
produce no additional output. The claim covers this invocation of
`main`. Relating its output to an independent reference function
requires a separate proof for the selected input.

On Wasm the host passes two zeros to the exported command. Lean tracks
each argument separately through the wrapper, including local spills.
It checks that the wrapper forwards both arguments in order and returns
the implementation's exit status. It also follows the constructor calls
that run before the implementation. A constructor
that changes `%lld` to `%llu` would change how a negative value prints.
Lean rejects that image, even if the original data segment is intact.
It also checks that the command drops the host print result before any
branch can use it.

On Linux x86-64, try building with `--target-cpu x86-64` and with
`--target-cpu portable`. A baseline build can clear a stack frame in
16-byte pieces. Lean checks the width of each write in the linked
entry, including the wider stores in a vectorized build.

To check a system-linker build, prefix the build command with
`HALE_NO_LLD=1` and run the same verification command on the new file.
LLD can put a thread-local offset directly in the instruction. GNU ld
can leave an instruction that reads the offset from the global offset
table. Lean checks which slot the instruction reads. The proof assumes
the loader fills that slot with the right offset before `main` runs.

This works for a single invocation on a fresh process with a quiet
runtime, successful calls and one signed print. The manifest records
the assumptions under `artifact.command`. Runtime services have contracts.
The command proof cannot tell you whether the allocator always succeeds
or how a concurrent worker would affect the output.

### Checking retries when a write can fail

Try `hale verify tests/lean/verification/settings.hl --lean store --lean-derive --check-lean store`.
Open the `idempotency` array of `store/MANIFEST.json`. A successful
create stores the row and sets the presence flag. Retrying the same
create now returns the conflict error. The receiver still holds the
first row. Similarly, a successful remove can be followed by a
missing-row error.

Compare `writes_<id>` and `execute_<id>` in `Proofs.lean` with the
simplified method. A saved local keeps its old value even after a
write changes the field. The root named by `projection_theorem` checks
the result and state against those instructions. A changed reply can
break this check while leaving the retry law true.

For the retry through `Panel::apply`, inspect the `storage` entry.
Its operation is `Register::install`. The generated proof follows
`Panel::commit` and uses the projected body of that exact operation.
The physical store must implement the observed update. After a known
commit, each immediate retry may commit or leave the observed state
unchanged. Both cases preserve the first result in storage, even if the
journal or reply changes. A lost reply alone cannot establish that the
first write committed.

The `history` entry goes further when the store can also account for
the ordered events and replies. Start at the first request. If an
attempt is refused before reaching the method, the observation stays
unchanged. If the reply is lost, both outcomes remain possible. A
delivered answer, even an application error, fixes the final state to
that of one execution. The theorem keeps each attempt's actual notice
and event sequence. It allows a changed reply on retry and needs the
external observer to name every event it wants to track. The observer
supplies two ordered event lists per state and request. `events`
describes execution, including typed rejection. `stopped` describes
refusal before execution, such as a logged dispatch failure.
Setting either to an empty list requires evidence that the selected
events were absent on that path.

The final request in `settings.hl` changes level 18 to 27, drops the
acknowledgement, advances a private journal cursor, then retries.
The retry reports 27. Reusing the first receipt, 18, would violate
the history even though both calls leave the stored level at 27.

Look up `Panel::apply` in `method_projections`. The generated
`lost_retry_F` proof uses the real invocation twice with a private
journal change in between. The observer sees the loss and the reply
in order. The proof quantifies over all journal values. It does not
require the author to name the journal in any claim.

A backend applies `private_history_F` to an attempt simulation and
evidence that every private step preserves the observed state, carries
no notice and emits no selected events. The resulting `states` proof
also preserves every observed intermediate post-state in that same
history, including the state just after a lost acknowledgement.
The implementation must account for the concrete delivery and journal steps. Running the
example with an ignored return value exercises the application logic
without proving physical delivery or durable storage.

The same analysis works on an ordinary call without a repository.
In `tests/lean/verification/thermostat.hl`, the method on a dial can
reject an adjustment or raise a running peak. The compiler finds the
repetition proof and transfers it to the API handler. See
`inferred_repetition` for these results. In `station.hl` the counter
increments on every call, so the compiler refutes the inferred law
while proving the five declared observations.

In `list_commit.hl`, `Recorder::replace` pushes a sample, replaces the
first element, then truncates the list to zero. The retry proof follows
the count and element choices through both calls. It covers the operation
and all three callers, including the `Monitor::forward` seam.

Try the same check on `fallback_reading.hl`. The meter uses a backup
when the reading is zero, then caps the result at seven. Change the
backup guard to `self.reading == 7`. Starting at 12 with a backup of
4, both programs return 12 and then 7. Only the changed program ends
at 4. The claim about the previous reading still holds, while the
second call refutes state preservation.

Look for `failure_theorem` to check that rejection preserves every
receiver field. It can stand even when the retry law fails. The
compiler uses the actual guard order and projects flat record fields
in declaration order. A failure after a write is outside this rule.
These results assume consecutive, serialized calls on the in-memory
receiver. Durability and externally managed transactions need their
own contracts.

`tests/lean/verification/catalog.hl`
uses the same projections for a parent with a bias and a repository
containing metadata and two samples. `source.samples.count()` selects
the live length and `old(source.samples.at(0) or 0)` selects the old
first value or zero for an empty list. The proof checks the second
sample and the record update separately. A method can repeatedly store
the wrong second sample yet still preserve its first post-state on retry.

In `tests/lean/verification/lease.hl` the first successful reservation
fills the slot. A retry reaches the full-slot guard. Look for
`rejection_handler` to see how the caller produces a substitute reply
from a saved input and then resumes the handler. The claims check
the reply and each field on both paths. A lost acknowledgement or a
refusal by an external store still needs the separate history contract.

### Checking a handler through a seam

In the same package, follow `method_projections` from `Panel::apply`
through `Panel::commit` to `Register::install`. The two sets of proofs
share the request and reply calculations. Follow `capture_F` and
`request_F` to the call, then `resume_F` to see which local receives
the returned word and which bindings use it. The seam must return
the old level. The handler must put that value in `result.previous`,
install key 7 and store the requested level clamped below at zero.
The receipt can be wrong even when both attempts leave identical
storage. Changing the reply leaves the state and effect laws available.

For a linked Wasm record handler, look up `dispatch_scope.entry` on
its artifact entry. That computation follows the exported command
through startup to the first decoded pair of calls. In `settings.hl`
the request at this boundary is 18. If a branch skips the pair, the
computation yields `none` and the individual method proofs remain
available. The prefix assumes a quiescent queue, successful allocations
and the stated runtime contracts. It does not prove that a reply was
lost or that the whole command completed.

When the source proof also supplies a pair of call sites, inspect
`caller_segments`. Each segment names a `registered` computation.
It checks which child the startup frame points to, the request read
from that call and the initial journal word, if present. In the
later pair in `settings.hl` the request is 27. Changing that journal
increment can invalidate this match while leaving the earlier pair
intact.

The `outcome` computation replays both calls on the same memory.
Check the result before using `verified`. An absent outcome leaves the
execution open. On the later pair the two calls return 18 and 27,
the stored level stays at 27 after the retry, and the journal moves
from 0 to 1. Follow `store.routed` to compare those receipts and
updates with provider attempts. The comparison requires `Implements`
and `ReportsWith` for the resolved store operation and `Routes` for
the queue. A loss can occur before admission or after the write.

In `tests/lean/verification/station.hl` the method on a child increments
a tag on every call. It has no retry marker. The same checks apply
with parent fields on both sides of the child, request fields in a
different order at construction, and arithmetic on the reply.
The generated theorem states the call and its required outcome.
Inspect the `Functional.invoke_` definitions for the actual sequence
and the `method_behavior_` roots for the checked substitution.

A function with both forms of evidence also has a `retry` entry
in `method_projections`. In `catalog.hl` the child lies between
two parent fields in declaration order. The retry pair puts both
parent fields first. `retry_view_F` checks that neither conversion
loses a field. `functional_retry_F` compares the executing call's
whole state and reply with the retry operation and transfers its
repetition law. A list count can therefore have different slot
numbers in the two views.

The `invocations_F` theorem describes all finite histories of actual
calls to `Functional.invoke_F` with the same request. In `lease.hl`
the first operation can return the prior quantity and the retry
can reject the lease. Every later retry returns that same rejection.
The handler's own theorem records its fallback reply instead.
The two histories agree on the final receiver.

A caller can restrict a non-idempotent operation to a stable input.
For example, in `holder.hl`, `take(q)` adds `q` unless it is zero.
Two calls to `read(1)` can change the state twice. A caller supplying
`q - q` instead will always take the read-only rejection branch.
Inspect `direct_repetition` for the caller's own proof or concrete
refutation. A direct proof also gives the lost acknowledgement and
retry witness for that caller. Composition through the unrestricted
operation remains open in both cases.

In `reservations.hl` the compiler discovers the same retry law through
an ordinary handler, seam and fallible method without a repository
marker. An unsuccessful call must keep the list count and its original
sample. Changing a stored value can break the element postcondition
while leaving the count, the handler response and repetition intact.

For an external implementation, `functional_history_F` transfers
a verified attempt to the same declaration order. Apply it to
`reports_F b h run events stopped info` for the store contract above,
or supply an independent simulation for the same observations.
The complete sequence retains each notice and ordered event list.
A lost acknowledgement stays lost, even when the method can
supply a fallback on a typed rejection.

## Inferring supporting invariants

A parent can refer to a direct child's fields. If a meter only raises
its peak, a gauge can call it through a seam and then copy
`self.probe.peak` into `self.observed`. For the claim
`require invariant(all gauges, observed >= 0)`, the compiler can infer
both `0 <= probe.peak` and `observed <= probe.peak`. The package checks
the supporting bounds together over every constructor and write.
Adding a child method that resets the peak to zero can break the
ordering even when the parent never calls it. The lower bound can
still hold. This reasoning assumes fresh child instances and leaves
the linked layout open.

The same induction applies to a handler using a repository. In
`lease.hl` the compiler infers `store.present <= capacity` over all
eight individual writes, including removal outside the handler.
Writing an excessive value before repairing it in the same method
can invalidate this invariant while preserving all five observations
at return. In `catalog.hl` the inferred `source.samples.count() <= limit`
uses the list length bound and the parent constructor. In both examples
`saturation.strengthened` identifies the claim that needed inference.

In `tests/lean/verification/lists.hl` the shelf saves its old length
before a push. To prove `old_size <= 4`, the compiler also discovers
the capacity bound on `items.count()`. The two-state laws include
a separate proof that every count stays in range. One checks that a
change preserves the first element when it stays live. Replacing it
with a constant breaks that claim while the capacity, fallback and
growth proofs survive. Only the live prefix is observable. A read after
truncation uses its fallback even when the old bytes remain in storage.

The group `appends` selects `Shelf::append`. Its two postconditions
observe one call from entry to return. If the shelf was empty the
first item must now equal the argument. The saved size must equal
the entry count, even if the shelf was full. Pushing `x + 1` instead
of `x` breaks only the first of these two obligations.

In `tests/lean/verification/delivery.hl`, the programmer writes just one
state invariant. This smaller program uses the same three updates.

```hale
locus Pipeline {
    params { delivered: Int = 0; staged: Int = 0; accepted: Int = 0; }
    fn admit(value: Int) {
        if value >= 0 { self.accepted = value; }
        else { self.accepted = 0; }
    }
    fn stage() { self.staged = self.accepted; }
    fn commit() { self.delivered = self.staged; }
}

group pipelines = { Pipeline };
main locus Delivery {
    claims {
        safe: require invariant(all pipelines, delivered >= 0);
    }
}
fn main() {
    Delivery { };
    let pipe = Pipeline { };
    pipe.admit(7);
    pipe.stage();
    pipe.commit();
    println(pipe.delivered);
}
```

The commit method copies `staged` to `delivered`. The requested property
alone would allow a negative value in `staged`. Hale follows the updates
back to `accepted`, where the admission method clamps negative values to
zero. The compiler starts with twelve facts true at initialization. Five
rounds remove nine of them. A final round changes nothing. Lean checks
the three remaining lower bounds together and extracts the requested
one. See `saturation.states` and `saturation.strengthened` in the manifest.

The same example checks an input-sized loop, a branch that writes a
local, a serialized counter, two arithmetic laws, syscall isolation and
termination. `tests/lean/verification/recurrence.hl` exercises the same
inductive sum with a nonzero starting value and a tail call. These work
with ordinary Hale functions and compiler-generated proofs.

## Checking one method

In `tests/lean/verification/methods.hl`, `group handlers = { Ledger::apply };`
selects just the write method. A separate logging method can use stdio
without invalidating the effect bound on the writer. The reference
function takes both fields at entry followed by the request. It returns
the previous balance.

The postconditions observe the balance after the call and check that
the other field stayed unchanged. Changing addition to subtraction
breaks the update law while leaving the return comparison true.
Changing just the return to the new balance breaks both reply claims
and preserves the state laws. The selected observations determine
which proofs apply.

## Checking control flow and field loads

Try `tests/lean/verification/progress.hl` with the artifact commands
above. The compiler retains the two countdowns and their caller.
Source proofs use a ranking and a call graph. The linked proofs check
that optimized instructions return without a host operation. The
`refine_` theorems go further. They show that the eliminated recursion
returns zero and that `loop_down` and `use_both` preserve negative
inputs and return the parity of nonnegative inputs. Lean proves these
equalities for every 64-bit input.

For a boundary case, try `tests/lean/regressions/read-site.hl` with
`--lean`. Both functions read `K`. The read inside the block refers
to the local and qualifies for `deadlock_free`. After the block, the
same name evaluates a global initializer that can sleep. The second
claim remains open.

In `tests/lean/verification/packed.hl`, a Boolean and four unsigned
fields share one receiver. Look at `bits` and `byte_offset` in the
manifest bindings. The linked proof checks the concrete load for
each field and quantifies over all possible contents of those bytes.
Even an object used only at construction has a representation.
A private field read is retained for that check.

Try `tests/lean/verification/ledger.hl` with the same commands. Its
`linearizable(all accounts, credit)` claim covers deposits into an
account with a balance, revision, flag and category. The balance is at
byte 16 on native targets and byte 8 on Wasm32. Follow `storage` in the
method entry to see why an update preserves the arena header and the
other fields. The history proof reads each new balance from the heap
returned by the preceding call. The command checks all four values,
so changing the category alone invalidates the proof even though both
versions print `22`.

On Wasm32, follow `runtime.execution` to `arenaSlot_runs`. For any
caller arena pointer, the linked setter writes its four bytes in
little-endian order and leaves every other byte alone. This check
does not establish that the pointer names a live arena.

The `exchange` theorem states when you can swap two calls. Each call
must leave the other's input fields and header alone. The theorem
compares serial orders. It assumes exclusive access during a commit.

`tests/lean/verification/record.hl` keeps its state in two records,
`active` and `backup`, and its claims name the fields by path. On
Linux x86-64, macOS ARM64 and Wasm32 the same commands check them against the
linked file. A receiver holds a pointer to each record, so Lean
follows each method one instruction at a time, as it does for the
session wrapper below, and works out what the method leaves in every
record word. `cells` in the method entry gives the pointer's offset
in the receiver and the word's offset in the record.
`transition_l1_m0` is what the source says `record` does to the four
state words. `update_l1_m0` says the linked method computes it, for
every state and argument, and `commit_l1_m0` says the method realizes
it on every run on a memory. That statement names no instruction: the
x86-64 build branches where another build might select, and each owes
the same transition. It has two premises you should read as
assumptions: the records and the receiver's pointers to them share no
byte, and the runtime routines the method calls leave them alone. Edit `self.active.last = 0;` to write `backup`
and the `frame` claim fails before any linked file is read.

The entry gives the pointer width as `pointer_bytes`. The native
targets use eight bytes. With `--target wasm32`, Lean follows
four-byte pointers at offsets 4 and 8 in the linked `Window` methods.
Every state word is still eight bytes. The `owned_l1_m0` theorem
derives the same result given a live mapping of those bytes and a
bound on writes by the arena routines. Construction, the allocator
implementation and the callers remain outside this check.

A locus can hold a child locus, and a claim over the parent can speak
of the child's fields: `preserves(all gauges, probe.peak >=
old(probe.peak))`. The linked check places the child's word behind the
parent's pointer to the child, at the offset the child's own layout
gives it, and follows the parent's methods with the child's inlined in
them. The child's method can also be called on its own, so it is a
case of the parent's claim as well: `commit_lL_mM` for it is
`HaleTrace.RealizesUnder`, which says what a run of the child's linked
method does to the parent's state words when the child is the one the
parent points to. Its entry has an `under` object with the child's
locus and the parent's pointer. A parent's method that calls the
child's as a separate routine is refused for now.

In `tests/lean/verification/lease.hl`, all six claims about `Kiosk`
can be checked on the model. The native record check refuses to lift
`Vault::reserve` into the parent because the fallible method returns
through a hidden pointer. A linked proof needs to account for that
pointer as well as the receiver and request.

An `@idempotent` method of a repository has one more linked theorem,
and it needs no claim. The model gives such a method a step,
`method_N`: the state after it and its reply, from the state before it
and the request. `handles_N` says the linked method does that step on
every run: it leaves its state words as `method_N` gives them and
delivers the reply `method_N` gives. Where the model proved the step
idempotent, `repeats_N` says the linked method repeats: run again at
once on the same receiver with the same request, it leaves the state
as the first run left it. `repeats_N` is not a second proof of
idempotence on the instructions. The linked method does the step, and
the step repeats.

The same holds one level up. The model composes a step for a caller
that adapts a request, makes one call to such a method and adapts the
reply, and the linked check holds the caller to it. In
`tests/lean/verification/settings.hl`, `Register::install` is the
method, `Panel::commit` a seam into it, and `Panel::apply` the API
handler over the seam: it takes a `Change` record and replies a
`Receipt`. All three have `handles_N` and `repeats_N`. The handler's
linked body reads the request record through the pointer it arrives
as, changes the child's state behind its own pointer to the child, and
returns a record it has just made, and its theorem is about the
composed step: that request, that state, that reply.
`tests/lean/verification/desk.hl` has a caller of another shape, which
keeps a field of its own beside the child, takes a request of two
words and replies a word it computes from the callee's.

A claim about one invocation of such a method follows it to the linked
code. `settings.hl` makes four. Three are about the handler:

```hale,fragment
receipt: require ensures(all changes, result.previous == old(store.level));
stored: require ensures(all changes, store.key == 7 && store.present == 1);
value: require ensures(
    all changes,
    store.level == choose(change.level < 0, 0, change.level)
);
```

and `prior: require refines(all commits, previous_level)` holds the
seam to a reference function. The model proves each from the method's
step, as `c_N`. The linked method does that step, so every run of it
satisfies the claim's condition on its own words:
`c_N_method_M_linked` is an `HaleTrace.Upholds`, which says that the
state words the run started with, its inputs, the state words it
leaves and the reply it delivers stand in the claim's relation. For
`receipt` that reads: the word of the record the run returns is the
level the child held when the run began. The claim is not proved again
on the instructions. `handles_M` ties the instructions to the step,
and the model's theorem ties the step to the claim.

The manifest lists each under `artifact.bindings`, with the claim's
ordinal, the method and an `observation` that says what the method
returns: a word, a record of one word, or nothing. A claim about a
method the linked check does not hold to its step stays with the
model, and its ordinal is in `coverage.model_only_ordinals`. What the
theorem is about is one run of one method. It does not follow the
claim through the method's callers or through the dispatch that
reaches it.

For an example with two methods, look at `calibration` in
`tests/lean/regressions/wasm-knob.hl`. Both `Board.tune` and
`Knob.replace` return the previous reading plus two. The audit checks
which method each proof covers, even though the returned words agree.
Swapping the two bindings' proof names, dropping one of them, or
calling a word result a receipt fails `hale ingest-lean --package`.
A group the target cannot fully bind keeps its source theorem.
For a native method that updates state without returning a value,
`method-commit` covers just that update. The proof makes no promise
about a reply.

None of this needs an annotation. `tests/lean/regressions/wasm-dial.hl`
has a handler over a child's method and no `@idempotent` anywhere. Its
two `ensures` claims select the handler, the model finds the child
method's step and composes the handler's from it, and both methods are
held to their steps on the linked code, with both claims bound. If the
child's method does not repeat (make it add to its field instead of
setting it), the claims are still bound: the handler is held to the
form of its step the claims are stated over, and the package simply
has no `repeats_N` for it.

The same goes for a method that claims name directly.
`tests/lean/verification/methods.hl` has a locus with one method,
`Ledger::apply`, and four claims about its invocation: what it returns
against a reference function, the field it updates, the word it
replies and the field it leaves alone. All four are bound to the linked
method. A native build would normally inline a small private method
like that and drop its body, so the compiler keeps the methods such
claims select for the check to read.

`artifact.methods` in the manifest has a row for each method with a
step. `"status": "linked"` names the theorems. `"status": "open"`
gives a reason, and means the linked check says nothing of that
method: it keeps what the model proved, and the rest of the package is
checked as usual. Open today is a method of its own that replies a
record.

A method that can fail returns whether it failed, and writes its reply
and the error's number through pointers the caller hands it. Its
linked body is held to the model's guarded step:
`handles_N` is `HaleTrace.Sends`, which says what the method leaves in
the state, the flag it returns, and what each of the caller's slots
holds at return. The error's number is the place of its constructor
in the declaration. That is how an error travels where no constructor
of its type carries a payload. Where one does, every error of the type
is handed over as an object, and a method that fails with it is open.
On Linux x86-64 the flag comes back in a byte register, so there the
statement is about the low byte of the word the method returns, which
is what its caller reads.
In `tests/lean/verification/store.hl`, `remove` is such a method. The same file has five plain methods that are linked on
both targets and two, `create` and `put`, that reply a record and are
open.

`tests/lean/verification/tally.hl` has methods that compute: `add`
counts up and adds its argument to a total, `raise` keeps the larger of
two values, `undo` subtracts, `cap` stores only past a limit. The
linked code adds to a word in place
and picks the larger value with a conditional move, and the proof
follows both. Sums wrap, in the source's transition and in the linked
method alike, which is why the fixture claims nothing about a sign.

## Checking interleaved requests

Run the worker with two different IDs and again with the same ID.

```sh
hale run tests/lean/verification/session_keys.hl 83 -7
hale run tests/lean/verification/session_keys.hl 43 43
hale verify tests/lean/verification/session_keys.hl --lean worker --lean-derive --check-lean worker
```

The program sends the first request, the second, then both again.
Expect one reply per distinct ID. The proof covers arbitrary finite
interleavings, including keys never delivered. Losing the acknowledgement
preserves the ledger and the visible publication. It assumes one live
worker, serialized handling, enough private storage, and no interruption
between publishing and recording the key. The theorem observes publication.
It cannot guarantee that a subscriber prints a reply.

`stamps.hl` uses a map and a different guard. In `identity_session.hl`,
the request ID and the destination lane both occupy a signed word.
They are distinct types. Replacing the recorded ID with the other ID
on the same request also breaks the proof, even though it typechecks.
Run the same commands with these file names to inspect the two variants.
The linked check in the next section covers the fixed-key example.

## Checking restart behavior

Use `tests/lean/verification/session.hl` for the keyed worker. Its
session theorem also proves that recovery safety in this model requires
both a marker that survives restarts and atomic publication with that
marker. Keeping the marker in a private Boolean fails the first condition.

On Linux x86-64, macOS ARM64 and Wasm32 you can check the same claim
against the linked file.
Build it and add `--lean-artifact app --check-lean pkg`. Lean follows the
handler's compiled wrapper one instruction at a time and holds every path
to the rules of a session: read the marker first, publish at most once
and only when it is unset, store the marker only after a publication
that succeeded. `c_0_runs` states that for every run: whatever the
registers hold at entry and whatever each load and call returns. The
manifest entry has `"abi": "keyed-handler"` and
`"evidence": "instruction-semantics"`. No byte pattern is involved, so
the proof does not depend on the target CPU. The premises are a live
receiver and the runtime contracts the specification lists.

For Wasm, use `--target wasm32` on both commands and pass
`--lean-artifact app.wasm` to the verifier. A branch on a marker byte
treats any nonzero value as true, so `c_0_runs` requires Boolean bytes
to be zero or one. `c_0_serves` relates the publications of a returning
wrapper to the model worker under the live receiver and ledger
premises. For a dispatch failure ending in panic, `c_0_abort` proves
that the worker tried to publish once and left the marker unset.
A reply can still have reached an observer unless the dispatch contract
rules that out. This terminal result supplies no successor worker.

In `retry.hl` the Wasm package also checks the method that submits
the request. Look for `keyed-sender` in the manifest. It proves one
request per successful call and checks that a failure goes to panic.
The local dispatch contract must insert the request. A subsequent
queue drain can change the queue again. The sender theorem does not
prove how many times the application calls it.

Remove `, session` and run `hale verify main.hl --lean pkg` on the
edited copy. Expect a failing exit status. The manifest records the
violation. `cd pkg && lake build` checks `counterexample_0`, which
shows the two replies. It cannot certify the failed claim.

## Checking a linked Wasm export

The supplied example has two exports. Only `quote` is in the source
group protected by `forbid reaches(quotes, effects(syscall))`. The other
export calls the host. From the repository root, with the Wasm toolchain
installed, run the following commands.

```sh
hale build tests/lean/verification/quote.hl --target wasm32 -o quote.wasm
hale verify tests/lean/verification/quote.hl --target wasm32 --lean quote.lean --lean-derive --lean-artifact quote.wasm --check-lean quote.lean
```

`--lean` writes the candidate proof. `--check-lean` runs Lean. Repeat the
same target, artifact and derivation flags for a later freshness or kernel
check. `Artifact.lean` embeds the entire module, so treat a shared proof
package as a copy of that binary.

The experimental `wasm32-env-notify-v1` profile expects a validated Wasm
module of at most 32 KiB with one `env.notify` function import at type
index 1. It supports unrestricted reachability from a single exported free
function. `c_0_bytes` proves that every path of decoded direct calls from
that export avoids the host and unknown code. Unsupported instructions
or an incomplete reachable region prevent the proof from checking.
The result concerns those bytes and that export. It says nothing about
who built the module or whether it calculates the right price.

## Standalone mathematical claims

A theorem can quantify over natural numbers and finite positions without
naming an executable function. For example, reversing a sequence can
leave a position unchanged only when its size is odd.

```text
claims {
    mirror: require theorem(
        forall(s: Nat, b: Fin<s>,
            implies(b == b.rev(), exists(k: Nat, s == 2 * k + 1)))
    );
}
```

`Nat` has no upper bound. `Fin<s>` ranges over positions strictly below
a previously bound natural `s`. Use `b.val` for a natural value,
`b.rev()` for reversal, `!(...)` for negation and `implies(p, q)` for
a local assumption. The size index is part of the type.

An ordinary check typechecks the statement and reports it as unchecked.
To request discovery and check the emitted proof, run

```sh
src=tests/lean/verification/finite_positions.hl
hale verify "$src" --lean positions --lean-derive --check-lean positions
hale ingest-lean --fold-imports --package positions -o positions-audit
```

Without `--lean-derive`, `--lean` lists the deferred law under
`not_emitted` with diagnostic kind `unchecked`. The `--json` flag exposes
the same status and assumptions. The topology retains an uncertified row.
Ordinary `Int` contracts, untyped `forall` in those contracts and
`theorem(all group, predicate)` keep their existing semantics. The
quantified types introduce no runtime representation.

## Who is trusted

The compiler supplies the model, the selected members and the projection
from checked bodies. Lean checks the proofs about those inputs. For
graph claims, HaleCore's `check`
decides whether a certificate establishes a claim, and `check_sound` —
proved once, in `lean/HaleCore`, and rebuilt by CI — says a certificate
it accepts implies the claim's denotation. A generated `Proofs.lean`
proves `check c m k = true` by `decide`, so the kernel evaluates the
checker on the stated rows and nothing else.

Only a certified source claim can receive a theorem. Refusal of its
graph certificate signals a compiler soundness problem. A rejected
artifact binding can also mean the supplied bytes fall outside the
supported profile. Both refusals fail the gate.

## Replaying the runtime models

A retry can arrive after the first reply was published but before its
marker was stored. The live-session model admits the second submission
and keeps the receiver with the first worker through the store. The
second worker can then observe the marker and suppress its reply.
A restart in that interval needs a separate recovery argument.

From the repository root with the pinned Lean toolchain installed,
choose a fresh output directory and run

```sh
scripts/check-runtime-models.sh target/runtime-replay
```

The script checks the session, arena allocation and reader theorems
and exercises their boundary cases. For independent replay, copy
`lean-toolchain`, `Runtime.lean`, `arena.lean` and `session.lean` from
the output directory to an empty directory and run there

```sh
export LEAN_PATH="$PWD"
lean -DwarningAsError=true -o Runtime.olean Runtime.lean
lean -DwarningAsError=true arena.lean
lean -DwarningAsError=true session.lean
```

The model checks run without a Hale compiler or a linked program. They
establish what follows from the runtime contracts in the runtime spec.
A claim about a binary also needs evidence connecting its instructions
to those contracts.

## The pilot

`tests/lean/pilot/pilot.hl` is a small shop — a gateway, four sharded
workers, a ledger, an archive and a treasury — with eight claims:

```hale,fragment
sharded:     cover keys(topic Orders in 0..=3): delivered_to(exactly_one shards);
lossless:    require no_silent_loss(topic Orders);
isolated:    forbid reaches(gateway, treasury);
wired:       require subscribes(some shards, topic Orders);
audited:     require publishes(some shards, topic Audit);
one_gateway: count publishers(topic Orders) == 1;
one_ledger:  count subscribers(topic Audit) <= 1;
boundary:    only edges shards -> ledger { publish Audit; };
```

Its package is committed beside it and `lake build`s in about three
seconds. `broken.hl` gives the gateway a hand in the treasury; `hale
verify` refuses it at the `isolated` line, and its package names that
claim as not emitted, verdict `violated`.

`families.hl`, beside it, declares the forms the shop does not — a
sealed vault, a publisher that names its purpose, two pools kept apart,
a seed whose every topic has a listener, a quiet birth, a secret nothing
reaches, a group whose routes lose nothing — and its seven theorems are
checked the same way:

```hale,fragment
confined:    require sealed(all vaults);
purposeful:  require attributed(all publish);
apart:       require separate_domains(all clocks, all pulses);
covered:     cover topic in seed(feed): subscribed_by(some listeners);
quiet_birth: forbid reaches(clocks, vaults) during birth;
no_secrets:  forbid reaches(clocks, effects(secret_use));
heard:       require no_silent_loss(all listeners);
```

`wide.hl` covers 4096 keys with one claim; the kernel checks it in
about a second, and the test suite holds that build under a budget so
the check's cost stays linear in the keys.

Two more gates stand behind every emission. The claim a package states
is spelled back as a Hale law from the indices it names and compared
with the law row's own form; a row whose two spellings differ gets no
theorem and is named in the manifest under `lowering round-trip`. And
`scripts/lean-corpus.sh`, nightly as the `lean-corpus` workflow, emits
and checks the package of every program in the repository that declares
a claim — the fixtures, the pilots, DNA's law fixtures and the DNA trees
— so a certificate Lean refuses anywhere in the corpus is seen the next
morning.

`annotations.hl` declares what an annotation does: two `bound` claims
over the walked graph (every user function and every interior of a
stdlib body or locus build the judgment walks, with its carried classes
and its calls, publishes and holes), an `@effects(causes: …)` on a
publishing function and an `@effects(depends: …)` on a subscribing
locus. Its four theorems are proved the same way; a `bound`'s
certificate is the weight table the compiler computed, which the kernel
holds to the site-count equations.

Each theorem is proved over a slice of the model — the rows its claim
can look at, the shared tables stated once — and HaleCore proves once
that a claim holding on such a slice holds on the whole. That is what
lets a kernel check a reachability claim over a program with sixteen
thousand call edges in seconds.

## Checking the Wasm allocator call

Build a module that retains the allocator. From the repository root
with the pinned Lean toolchain and Wasm linker on your path, run

```sh
cargo build --release
target/release/hale build tests/lean/verification/linear.hl --target wasm32 -o target/linear.wasm
scripts/check-wasm-allocator.sh target/linear.wasm target/wasm-allocation
```

Use a fresh output directory. The proof checks which flag the wrapper
reads, which private function it calls and how it passes the low
32 bits of size and alignment. It assumes a validated module, a
trustworthy linker name map, unshared memory and a readable, stable
flag. A failed allocation with the flag set leaves the continuation
open. The private allocator's capacity and storage effects need
separate proofs.

The script writes `MANIFEST.json` only after kernel replay. Copy
`Artifact.lean` and `lean-toolchain` into an empty directory and run
`lean -DwarningAsError=true Artifact.lean` there to repeat the check.
The embedded module is a little-endian integer with a high sentinel
byte. Compare `input.wasm` with the executable you intended to check.
The candidate generator is unnecessary for replay.

## What is covered today

The projection (RFC #2332, LN1 and LN2) carries the reachability forms
(`forbid reaches` with `via`, `avoiding`, `during` and an `effects(…)`
destination, `only edges`), the endpoint forms (`require publishes` /
`subscribes`, `count`), `cover keys` with a stated interval, `cover
topic in seed`, `require no_silent_loss` over a topic or a group,
`require sealed`, `require attributed`, `require separate_domains`,
`bound C <= N on paths from G`, `@effects(causes: …)` and
`@effects(depends: …)`. From LN3, a group declared as a set difference
(`group g = program except { … };`) is a `groupDefs` row, and the
package proves `groups_defined` — the stated members are the base's
less the exclusions — before any claim over it; and `require
listens(all G, loopback)` is a theorem over the model's `listens` rows,
each listener a declaration builds with whether its constant address is
on the loopback interface; and `forbid builds(G, T { f })` is a theorem
over the model's `builds` rows — every construction site, with the type
it builds and the fields it sets — and the `locusBuilds` and `hooks`
steps the construction walk takes, proved from a closure certificate
that holds the group's functions and everything the walk reaches; and
`forbid flows(T.f, args(G))` is a theorem over the model's
data-dependence graphs — every value of every body with the types it
holds, every explicit dependence, every call site and its callee —
proved from a certificate that states each function's summary (which of
its inputs its return depends on, re-checked by a closed set for every
input it leaves out) and the values the sources reach, upward through a
return to every caller and downward into a callee and back out through
the caller's summary alone.

Try `tests/lean/verification/logging.hl` on a native target with
`--lean` and `--lean-derive`.
A recorder writes through the standard logger. The claims ask whether
the program can bypass that logger, whether the recorder can reach
HTTP and whether it can use secrets. Open `Model.lean` and follow
the `expanded_` edges into the library and back to the channel.
Each call site has its own interior vertices. The execution model
also has a direct delivery from the recorder to the channel.
In `Derivation.lean`, `c_2_combined` checks both ways to reach the
channel. `c_2_runs` applies the result to running frames, queued
senders and the projected paths starting at those frames. The
empty path tests the frame itself.

To see why the extra check matters, change the first claim's source
from `program` to `writers` and add `println(0);` inside `Channel::send`.
The library path passes through the avoided logger, but the direct
delivery bypasses it. The package keeps all three model theorems.
Only the first execution result moves to `runs_skipped`. The other
two still check. This example uses a native transport and clock.

A certified row outside the projection appears in `MANIFEST.json`
under `not_emitted` with its reason. Examples include a built-in
`@budget` dimension, a flow law of an imported main's world and a
non-integer key filter. From LN4, the temporal
claims — `require always(P)`, `require before(e₁, e₂)`, `forbid
concurrent(e₁, e₂)` — are theorems over the transition system below, each
proved from its inductive invariant: Lean checks that the invariant holds
at the start and, for every step, a linear certificate that the step keeps
it, then the claim's own certificate from it. `require eventually(P)
under fair(G) decreases V` is a theorem about every run fair to `G`'s
steps, proved from a ranking certificate, and `require conserves(C) across
G` from each step's least and most move of `C`.

## Checking the runtime reservation in one executable

An allocator can reserve space in its current chunk or leave that
path for more work. On Linux x86-64 or macOS ARM64, check the first part on an ordinary
unstripped build. Run these commands at the repository root with the
pinned Lean toolchain on your path and a fresh output directory.

```sh
cargo build --release
target/release/hale build tests/lean/verification/ordinary.hl --target-cpu portable -o target/app
cargo run --release -p hale-cli --example check_reservation -- target/app target/reservation
```

The checker writes `MANIFEST.json` only after Lean accepts the package.
It records the file and source digests, the selected window, the
premises and the open work. A hit must return the aligned address after
exactly one cursor store. On a miss the proof stops at the first
uninterpreted instruction with no data store. It cannot establish what
the rest of the allocator does.

For independent kernel replay, copy `lean-toolchain` and `Artifact.lean`
to an empty directory and run `lean -DwarningAsError=true Artifact.lean`
there. This checks the propositions about the embedded bytes. Binding
those bytes to a given file also requires checking the executable digest
and the symbol mapping. Run the checker again against that file in a
fresh directory and compare the two sources and manifests.

## The derivation, re-derived

Everything above takes the model's rows as given: `check_sound` says a
certificate establishes a claim *about the stated edges*. From LN5, a
package emitted with `hale verify --lean <dir> --lean-derive` also states
the rows those edges were derived from — the call sites as the checker
typed them, the send and subscription sites with the wire each names,
the adapters a main binds, the publishes inside the standard-library
bodies the walk absorbs, the subject and topic tables — and proves
`derivation_checked`: what HaleCore derives from those rows is exactly
what the package states. The kernel re-derives the bus graph itself,
including the rule for when two wire patterns overlap, and the direct
call graph from the typed sites; a call through an interface, and a
call into or out of a standard-library body, is carried from the
compiler and counted in the manifest rather than re-derived — the next
slice. The check is off by default (the kernel compares every edge; a
DNA tree's take about a minute) and runs over the whole corpus nightly,
where a generated program's claims are also held to three readers at
once: the generator's own oracle, the compiler and the kernel
(`crates/hale-cli/tests/lean_differential.rs`).

## Checking the allocator's mutex calls

Use an unstripped Linux x86-64 or macOS ARM64 executable and a
fresh directory. With the pinned Lean toolchain on your path, run
these commands at the repository root.

```sh
cargo build --release
target/release/hale build tests/lean/verification/ordinary.hl -o target/app
cargo run --release -p hale-cli --example check_allocator_lock -- target/app target/lock
```

The checker resolves the public allocator, its private core and both
mutex imports in that file. Lean checks that the wrapper passes the
original arguments to the core. With a null arena, the wrapper must
consistently delegate or consistently return zero without calling
anyone. To see which case the proof checks, evaluate
`HaleLock.returnsNull lockABI wrapper` in the package. A true value
means a direct zero return. A shared allocation must call lock
and unlock on the same mutex around that call and return any non-null
result unchanged. A null result leaves the error handling after
unlock open. The proof assumes returning calls that follow the ABI.
It cannot tell you whether the lock succeeded or the core reserved
valid storage.

After success, `MANIFEST.json` names the file and source digests,
addresses, assumptions and remaining work. To replay just the proof,
copy `Artifact.lean` and `lean-toolchain` into an empty directory and
run `lean -DwarningAsError=true Artifact.lean` there. To check the
binding to the file as well, repeat extraction in another fresh
directory and compare the sources and manifests.

## What a verdict means

LN5's second half ties the denotation to a run. `HaleCore.Semantics` is
an operational semantics of the locus graph over those same lower rows:
instances are born in the tower's order, children first, or spawned
under a fresh index when a body or a default builds a locus outside it;
a running frame calls a site of its function, or publishes a concrete
subject under one of its wires; a published message is delivered to
every subscription whose pattern it lies under on an alive instance, and
to the adapter whose bound wire it is, until it is dropped; frames
finish, a failure reaches the handler its parent declares for that
child, instances are torn down. Every frame carries its cause — the frame that
called it or whose publish it handles — and the abstraction theorem,
`forbidReaches_semantics`, says: when the model's edges are the lower
rows' derivation, a certified `forbid reaches(SRC, DST)` means that in no
reachable configuration does a function of DST run as a root of SRC or
at the end of a chain of selected calls and deliveries from one.
For example, a function in both groups violates the law even with
`via { bus }` and no messages. The check starts at each function left
after phase selection and masking. It tests that function before
following any outgoing edge. Regenerate older packages with
`hale verify --lean` to get this statement introduced in schema 14. A package emitted with
`--lean-derive` states each such claim's reading over its own executions
(`c_<ordinal>_runs`), lifting the claim from its slice to the whole model
with a check the kernel decides. What the theorem does not say is said
too: a chain through a lifecycle hook or a failure handler is not an edge
of the model, and the lowering and the runtime are outside the semantics.

For `only edges` and `@effects(causes: …)`, `--lean-derive` also
checks the law on the full graph. The resulting `c_<ordinal>_runs`
covers the history of each running frame or queued sender. Each
matching crossing has a grant for every possible topic label. Each
delivery from the named publisher or its descendants has a handler
whose known effects belong to the allowed set. These readings assume
faithful group and effect rows. See `derivation.runs_skipped` for
cases where the additional check exceeded its budget or the full
graph could not establish the law.

### Reusing a checked exclusion

`Language.Substitution` in `lean/HaleCore` can join the compiler's
existing closure certificates across a binding, including a callback
through a reachable hole. Each part uses its own generated
`model_<ordinal>`, `claim_<ordinal>` and `cert_<ordinal>`. For instance,
with the `Model`, `Claims` and `Certs` modules of the `pilot.hl` package
and `Language.Substitution` imported, this checks the identity binding.

```lean
open HaleCore HaleCore.Composition
def parts : List Part := [{ model := model_2, claim := claim_2, cert := cert_2 }]
#guard (compose? parts model_2 claim_2).isSome
```

For multiple components, give each part a `qualify` function mapping
its local indices into the common function table. Supply the full
joined model and desired group or effect exclusion to `compose?`. It
checks root coverage, selected steps and forbidden observations before
returning a standard certificate. `none` leaves the claim unresolved.
The caller remains responsible for supplying the actual joined tables.

Run `scripts/check-composition.sh` to exercise the compiler pilots, or
pass a trusted local package directory and the ordinal of an exclusion.
The script checks the returned certificate and rejects a missing one.

### Following a message

```sh
hale verify tests/lean/verification/watch.hl --lean watch-proof --lean-derive --check-lean watch-proof
```

The gauge publishes on `buoy.north`. The receiving locus declares a
dependency on `buoy.**`. The kernel checks the concrete subject against
the declared pattern. It also checks every incoming path to a method of
the locus, including calls through helpers. The same check on
`tests/lean/pilot/annotations.hl` follows the archive's input back to
the earlier planning message. A supervision failure starts a new chain.

The `indirect` claim rules out calls from the sensor to the watch.
Remove `via { calls }` and Hale reports a path through the bus.
It matches the wire `buoy.north` against the subscription, even
though the publisher wrote `Tide`. The declaration controls which
grant can cover that edge. A literal publication on the same wire
would still reach the watch and would need a named topic to be granted.

Regenerate older packages to use schema 15. In `Derivation.lean`,
`c_1_visible` covers running frames and queued
senders. It still applies after the sender finishes. The effect
exclusion `public_data` gets the same treatment in `c_2_visible`.
The two `_runs` roots use those proofs. Neither promises that the
watch will run.

The gauge also asks for `no_silent_loss`. The manifest distinguishes
two results. The source sites exclude swallowing, shedding and
discarding on the selected route. Counting what happens at runtime
also needs `Execution.Journal.honors`. Under that contract two
identical publications can leave one copy pending and one reported
failure. An unexplained removal violates the contract. A pending
copy can stay pending indefinitely.

## The transition system

The temporal tier (RFC #2332, LN4) reads a program as a transition
system. Every step the runtime can take is a row of the model's
`transitions`: a locus's birth, its `run`, a delivery to a handler, its
teardown, a failure handler, a call from outside, `fn main`, a message
arriving on a bound topic. Each row says what the step publishes and how
many times — at least the sends its own body makes before anything could
leave it, at most what every call it reaches could add (unbounded through
a loop or a recursion) — and what it builds and writes. A step the
compiler cannot see through, such as an `on_failure` body, says so and
is read as able to publish anything.

From those rows the compiler builds `Sys`: counters for every subject
(`published`), every subscription (`pending`, `delivered`), every locus
(`born`, `ran`, `ended`, `spawned`) and every send a step has begun and
not yet made (`owed`), and for every step a guard — a delivery needs a
pending message and a live instance — and how far it moves each counter.
Each send is a step of its own, so another thread's work can fall
between a handler's sends, as it can in the program. Payloads, keys, the order of a queue and the values
of locus state are abstracted away. HaleCore defines the same system
(`HaleCore.Sys`) so that a temporal claim's certificate can be checked
against it.

A program can also say on whose authority each locus runs:

```hale
principal operator holds reviewer;
principal reviewer;

@runs_under(reviewer)
locus Review { params { n: Int = 0; } }
```

A locus without `@runs_under` runs under its owner's principal, and the
main locus under the program's own. The check refuses a locus that runs
under a principal its owner does not hold, so authority only narrows down
the ownership tree. The model states one `runs_under` row per instance.

A temporal claim's certificate is linear arithmetic, nothing more. For a
step and an invariant atom, the compiler finds multipliers showing that
the invariant and the step's guard imply the atom after the step — moved
by the least the step can move it — and Lean re-checks the sum
coefficient by coefficient (`FCert.sound`, proved once in HaleCore). A
wrong invariant has no such certificate for some step, and the compiler
names that step at the claim; a certificate tampered with in the package
is refused by Lean, which is reported as a soundness bug, never a
verdict.
