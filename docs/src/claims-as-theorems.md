# Claims as Theorems — the Generated Lean Package

`hale verify` judges every claim in a program over one model of it (the
[Application Model](./the-model.md)). Since decision F.69 it can also
write that judgment out as a **Lean 4 package**: the model as a
definition, every certified claim as a theorem, and every theorem proved
from a certificate the compiler emits and a verified checker re-checks.
A Lean kernel then confirms what `hale verify` reported, independently of
the compiler that reported it.

Nothing new is written by hand. **The Hale source is the only input**:
what is proved is exactly the claims and constitutions in the program,
and the Lean directory is an output, regenerated every time and refused
if edited.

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

For a boundary case, try `tests/lean/regressions/read-site.hl` with
`--lean`. Both functions read `K`. The read inside the block refers
to the local and qualifies for `deadlock_free`. After the block, the
same name evaluates a global initializer that can sleep. The second
claim remains open.

## Checking state changes in an application

The scoreboard example keeps a high score and adds points for three
rounds. Its claims cover the initial high score, monotonic updates,
the loop result and the maximum function. No proof file is needed.

```sh
hale verify tests/lean/verification/scoreboard.hl --lean scores.lean --lean-derive --check-lean scores.lean
```

Open `MANIFEST.json`. The `record` method writes the high score and then
copies it into another field. The invariant ranges over all sequences
of completed calls from the modeled initial states. Check `not_emitted`
for claims without a theorem.

These theorems are about the application model the compiler projects
from the source. They say nothing about a particular executable.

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

## Checking restart behavior

Use `tests/lean/verification/session.hl` for the keyed worker. Its
session theorem also proves that recovery safety in this model requires
both a marker that survives restarts and atomic publication with that
marker. Keeping the marker in a private Boolean fails the first condition.

Remove `, session` and run `hale verify main.hl --lean pkg` on the
edited copy. Expect a failing exit status. The manifest records the
violation. `cd pkg && lake build` checks `counterexample_0`, which
shows the two replies. It cannot certify the failed claim.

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
