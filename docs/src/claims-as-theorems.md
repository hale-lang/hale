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

`MANIFEST.json` lists the typed requirements in `obligations`, the
emitted term ordinals in `term_proofs` and refusals in `not_emitted`.
A theorem about the projected return value leaves timing and machine
behavior open. The execution theorem applies to the stated model.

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
Lean refusals show the record. On Linux x86-64, if the record names
another linker or leaves it unknown, try the same source and target
with `ld.lld` on `PATH` and `HALE_NO_LLD` unset. Compare the two
results to see whether the link matters. A system-linked command
can also pass. The record supplies no proof evidence.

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
be inlined into the checked instructions. The resulting entry still
has to decode in full.

Use ordinary `@export` for a public callback. On macOS ARM64 and Linux
x86-64, the checker follows the call to `lotus_reentry_arena` and checks
the live TLS path. On Wasm it checks the export and any constructor
wrapper. These proofs assume same-thread native re-entry or successful
Wasm `_hale_start`. Allocation success remains a premise. Each eligible
private enclosing caller receives its own refinement theorem.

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

The two `_bytes` theorems check the private function. Each primitive
is a real call in the expanded application model. Lean checks the order
of calls and the arguments, including the copy back to the caller's
arena before the temporary arena goes away. Under the contracts for
these runtime calls the result agrees for every NUL-free input.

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
and release calls around the unrolled loop. They assume successful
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

On Wasm the command check follows the constructors first. A constructor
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

## Inferring supporting invariants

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

The `exchange` theorem states when you can swap two calls. Each call
must leave the other's input fields and header alone. The theorem
compares serial orders. It assumes exclusive access during a commit.

Run `tests/lean/verification/retry.hl` to exercise keyed dispatch.
The caller and runtime use a 64-bit payload size on both targets.
The two requests produce a single printed reply of `7`. Use the same
artifact commands to check the live handler on either target. The
`session-publication` binding checks the conditional branch around
dispatch and the store to the private ledger. Lean checks all finite
interleavings of the modeled workers under exclusive handler access.
This guarantee ends when the worker is replaced.

In the same package, `artifact.allocator` names a separate proof over
the linked private arena allocator. It checks alignment, capacity and
the cursor update for a reservation in a live chunk. Repeated successful
bumps in the same chunk give disjoint storage. On the first allocation
or a capacity miss, `arena_growth` checks how the runtime chooses a chunk
size and applies its byte budget. Assuming the provider returns an empty,
disjoint chunk of that size, the new reservation fits and later writes
stay separate from earlier live allocations.

`arena_serialized` follows successful shared reservations from an
empty arena through repeated growth. On native, Lean checks that the
wrapper locks and unlocks the same mutex around the allocation call.
A contender can block while the current worker holds a new chunk.
The proof recovers the serial order of the grants, keeps allocations
in earlier chunks live and checks the total against the byte budget.
For example, a new 64-byte chunk can bring the total from 64 to 128
when the limit is 128. A limit of 127 rules out that growth step.

Most of these allocator results begin from a pattern. Lean checks that
the linked allocator contains a particular instruction sequence and
proves the properties of the model that sequence was written down
from. The manifest marks such a proof with `"evidence": "template"`.

On Linux x86-64 one part goes further. Look for `reservation` under
`allocator` in the manifest. For that proof Lean follows the linked
instructions themselves, from every possible register and memory
state at entry, and shows that a request either returns the pointer the
model computes after storing the new cursor once, or leaves for the
growth path having written nothing. Its evidence is
`instruction-semantics`. Try `--target-cpu znver3` on
`tests/lean/verification/session.hl`. The pattern checks refuse that
build because the compiler ordered the instructions differently. The
`arena_fast_path` theorem still holds.

What if another worker checks a pointer while the arena grows? The
native session package models the shared reader starting from the head
it acquired. Adding a chunk leaves that chain intact. An address found
in the old chain still belongs to the new one. The reverse can fail.
For example, a new chunk with payload bytes 552 through 615 makes 615
a match even if the first grant only covers bytes 552 through 559.
The reader checks capacity, so a match alone cannot justify reading
that byte. This proof assumes published links and capacities stay
fixed. It does not check the reader's machine code.

The proof assumes the mutex contract, a fresh mapped block from the
provider and no reset or reclamation during the history. Wasm requires
unshared memory and one non-reentrant agent. A Wasm proof here gives
no guarantee about shared-memory threads.

## Auditing an entire proof package

The importer wraps long groups of theorem roots before it computes
the digest of the generated Hale source.

Run the following in the repository with a trusted compiler and Lake
project. Use a fresh directory for each import.

```sh
src=tests/lean/verification/delivery.hl
hale build "$src" -o delivery
hale verify "$src" --lean native.lean --lean-derive --lean-artifact delivery --check-lean native.lean
hale ingest-lean --fold-imports --package native.lean --artifact delivery -o audit-native
hale verify audit-native/main.hl --lean graph.lean --lean-derive --check-lean graph.lean

hale build "$src" --target wasm32 -o delivery.wasm
hale verify "$src" --target wasm32 --lean wasm.lean --lean-derive --lean-artifact delivery.wasm --check-lean wasm.lean
hale ingest-lean --fold-imports --package wasm.lean --artifact delivery.wasm -o audit-wasm
hale verify audit-wasm/main.hl --lean graph-wasm.lean --lean-derive --check-lean graph-wasm.lean
```

The package import writes `declarations.jsonl`, `roots.txt`, the Hale
dependency graph and `coverage.json`. Inside `package`, compare `claims`,
`model_theorems` and `linked_claims`. These count distinct claims even
when a group requires multiple bindings. Check `open_ordinals`,
`model_only_ordinals` and `call_sites` separately. Supplying `--artifact`
checks the hash of the linked file. Inspect `holes` and `flagged` and
verify the generated application to check the five dependency policies.

To measure the whole verification fixture directory from the repository
root, run `python3 scripts/verification-coverage.py --hale hale results`.
Use an empty destination path that does not yet exist. The script builds
the supported programs on the host and Wasm32. The summary lists
platform exclusions under `excluded`. The JavaScript import requires
Wasm32 and the logger with a threaded adapter requires a native host.
The normalization example tests library reachability on both targets. It checks the generated graph with Lean and retains
open claims in `results/report.json`, including the deliberately
unprovable fixture. A missing target profile falls back to model
coverage. A failed package audit makes the command fail.

The companion `results/summary.json` separates claim counts, call
sites, enclosing proofs, receiver methods with storage and exchange
proofs, closed commands and whole-program proofs by
backend. Look in
`unchecked_calls` for the fixture, caller, callee and source site
behind each gap. Repeated calls count separately.

The delivery example has eight linked claims. The inlined price
calculation in `charge` has a separate refinement. The command proof
checks the print of `29` and the pipeline fields `[3, 3, 3]`. Neither
the count of linked claims nor the count of callers includes a proof
of the entire runtime. All counts are relative to the manifest.
The import cannot discover a requirement that was never stated.

## Importing a Lean theorem as a Hale application

Run this in a trusted, built Lake project. Substitute the module and
fully qualified theorem names. To try the example, build
`tests/lean/verification/mathematics.lean` as the module `Example`.

```sh
hale ingest-lean --module Example Example.headline -o graph
hale verify graph/main.hl --lean graph.lean --lean-derive --check-lean graph.lean
hale ingest-lean --module Example Example.unsound -o suspect
hale verify suspect/main.hl
```

The second example deliberately fails `no_custom_axiom`. Its statement
is just `True`. Follow the proof edge to `Example.onlyInProof` in
`suspect/coverage.json` to see why. The five checks also cover missing
dependencies, `sorry`, unsafe code and native reduction. They audit
what the theorem depends on. Lean remains responsible for type-checking
the theorem itself.

For an existing declaration dump use
`hale ingest-lean graph/declarations.jsonl Example.headline -o replay`.
This mode trusts the supplied rows. Missing bodies in older dumps can
leave holes. For a large library, place `--fold-imports` immediately
after `ingest-lean` to combine imported declarations by top-level module.
The report still records every original statement and proof dependency.
The counts are relative to the named theorem, so unrelated library
declarations do not count toward coverage.

## Checking restart behavior

Use `tests/lean/verification/session.hl` for the keyed worker. Its
session theorem also proves that recovery safety in this model requires
both a marker that survives restarts and atomic publication with that
marker. Keeping the marker in a private Boolean fails the first condition.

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
Each call site has its own interior vertices. Lean checks the
reachability claim over those edges. The execution model still
contracts library bodies, so `runs_skipped` explains why the expanded
proof has no corresponding execution theorem.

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
reachable configuration does a function of DST run at the end of a chain
of calls and deliveries from a root of SRC. A package emitted with
`--lean-derive` states each such claim's reading over its own executions
(`c_<ordinal>_runs`), lifting the claim from its slice to the whole model
with a check the kernel decides. What the theorem does not say is said
too: a chain through a lifecycle hook or a failure handler is not an edge
of the model, and the lowering and the runtime are outside the semantics.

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
