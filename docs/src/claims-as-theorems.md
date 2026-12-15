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

## Who is trusted

The design is the de Bruijn one: the compiler is **not** trusted. It
emits the model, the claims and the certificates; HaleCore's `check`
decides whether a certificate establishes a claim, and `check_sound` —
proved once, in `lean/HaleCore`, and rebuilt by CI — says a certificate
it accepts implies the claim's denotation. A generated `Proofs.lean`
proves `check c m k = true` by `decide`, so the kernel evaluates the
checker on the stated rows and nothing else.

Lean never computes a verdict the compiler did not. A theorem exists
only for a row the judgment certified, and a certificate Lean refuses
is reported as what it is: **a soundness bug in the compiler**, at the
claim's line, failing the build. It is never an override, and never a
reason to edit the package.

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
the caller's summary alone. A certified row the projection cannot yet
state — a built-in `@budget` dimension, a group selecting a stdlib
module (but as a `forbid flows` law's sinks, stated by the module's
path), a flow law of an imported main's world, a key filter that is not an integer, an `effects(…)`
destination whose walk enters a stdlib body or a locus build — is
listed in `MANIFEST.json` under `not_emitted` with its reason, and is
never a theorem the kernel did not check. From LN4, the temporal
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
