namespace HaleCore

/-- The `ANALYSIS_SEMANTICS_VERSION` of the compiler whose results this
model's denotation describes (`crates/hale-types/src/evidence.rs`). The
emitter refuses to write a package when the compiler's constant differs:
a verdict the judgment moved is not one this denotation was written for.
When `ANALYSIS_SEMANTICS_VERSION` moves, this moves in the same change
and the denotation is re-read against the new results. -/
def analysisSemanticsVersion : Nat := 10

/-- The schema of the generated package (`MANIFEST.json` `schema`): the
module names, the shape of `Model`, `Claim` and `Cert`, the theorem
naming. A reader of a package compares this before anything else.
Schema 2 (LN2a): `Model` gains the sealed, phase, label, attribution,
placement, seed-topic and function-publish tables; `Claim` gains
`during`, the `effects(…)` destination and the sealed, attributed,
separate-domains, seed-cover and group no-silent-loss families; the
`cover keys` certificate is the stated rows, not a recipient list.
Schema 3 (LN2b): `Model` gains the walked graph, the effects, the locus
subjects and the upstream rows; `Claim` gains `bound`, `causes` and
`depends`; each theorem is proved over a slice of the model
(`HaleCore.Slice`), named `model_<ordinal>`.
Schema 4 (LN3, F.69 set algebra): `Model` gains `groupDefs`, the groups
declared as differences (`group g = base except { … }`), and a package
with any proves `groups_defined : groupDefsOk model = true` before its
claims: the stated members are the base's less the exclusions.
Schema 5 (LN3, GH #2227): `Model` gains `listens`, the listeners the
program's declarations build, each by its owner (a function or a locus)
and whether its address is a constant in the loopback class; `Claim` gains
`requireListens`.
Schema 6 (LN3, GH #2224): `Model` gains `builds`, the construction sites
the program's declarations hold, each by its owner, the type it builds (by
the package's type table, `none` when unresolved), whether that type is a
standard-library interior, and the fields it sets (by the package's
field table) and, for a row in a locus param's default, that param;
`locusBuilds` (each by the owner whose code builds it, with the params the
literal supplies, transitive through the defaults a build evaluates) and
`runs` (the hooks a build runs, and the functions an evaluated default
calls), the steps the construction walk takes beyond the call edges; `stdTypes`, the
types an interior can build; `Claim` gains
`forbidBuilds`, whose certificate is a `closure` holding the roots.
Schema 7 (LN3, GH #2226): `Model` gains the data-dependence graphs —
`fnodes`, every value of every declaration by its index in the package's
flow table, with its kind, the named types it holds (by the type table,
`none` when untyped), a read of a field the field table names, and the call
input, function input, return or call value it is; `fedges`, the explicit
dependences; `fcalls`, each call site's callees (a function, a
standard-library path, or unknown); `Claim` gains `forbidFlows`, whose
certificate `flows` is a summary relation with a closed set for each input
it leaves out and the values the sources reach up and down.
Schema 8 (LN4, F.41's second phase): `HaleCore.Sys` — the transition
system, its counters, linear atoms, steps (guard, effect bounds, teardown)
and `Sys.Reach`; `Model` gains `sys`, stated for a package with a temporal
law and empty otherwise.
Schema 9 (LN4, the safety claims): `HaleCore.Temporal` — linear
certificates (`FCert`, checked densely over the counters and proved by
`FCert.sound`), inductive invariants (`InvCert`), and `Claim` gains
`always`, `before` and `apart` over `Model.sys`, each with its
certificate.
Schema 10 (LN4, progress and conservation): `HaleCore.Progress` — runs
(no teardown), weak fairness per step, `Sys.eventually` and
`Sys.conserves`; `Claim` gains `eventually P G born` (proved through a
ranking: `ProgressCert`, with `checkEventually_sound`) and `conserves C G`
(each step of `G` moves `C` by exactly zero, or cannot fire).
Schema 11 (LN5, the reference derivation): `HaleCore.Lower`, the lower
rows a package may state beside its model — the call sites as the checker
typed them, the send and subscription sites, the adapters a main binds,
the publishes inside absorbed standard-library bodies, the subject and
topic tables, `member_of` — and `HaleCore.Derive`, which derives the
reachability graph's edges, the function publishes, the subscribers at
each topic, the locus subjects and the routes from them; a package emitted
with `--lean-derive` states `lower` and `full` (the model with every edge)
in `Lower.lean` and proves `derivation_checked : derivationOk lower full =
true` in `Derivation.lean`.
Schema 12 (LN5, the semantics): `HaleCore.Semantics` — the operational
semantics of the locus graph over the lower rows (`Prog`, `Config`,
`Trans`, `Exec`) and the abstraction theorem `forbidReaches_semantics`;
`Lower.wf` (every stated pattern well formed) is part of `derivationOk`;
the derivation's bus hops include an absorbed publish delivered to a
subscription; a package emitted with `--lean-derive` states `prog` and,
for each `forbid reaches` theorem inside budget, its reading over the
executions, `c_<ordinal>_runs`.
Schema 13: directEffects replaces labels for effect destinations.
Schema 14 (GH #2520): both destinations use zero or more steps from
unmasked roots. The execution statements share `InScope`.
Schema 15 (GH #2555) keeps literal route membership separate from
named endpoints. Bus edges carry only the sender's declared topic.
Contracted exclusions cover pending senders via `c_<ordinal>_visible`. -/
def packageSchema : Nat := 15

end HaleCore
