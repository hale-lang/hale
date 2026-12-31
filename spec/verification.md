# Static verification surface

This page is the canonical catalog of the compile-time **checks** the
toolchain runs beyond ordinary type-checking — the structural and
semantic guarantees a program earns at `hale build` / `hale check`
time. It describes shipped behavior; the verification roadmap that drove
these checks — now delivered — is recorded in GitHub issue #18 (closed).

Two severity levels exist:

- **error** — fails the build (`Diag::is_error()` is true).
- **warning** — surfaced but non-fatal; the only non-error diagnostic
  Hale emits. Used where the flagged shape is a real smell but can be
  legitimate, so the call is left to the author.

Most checks run in the bundle-level passes of
`crates/hale-types/src/check.rs` (`check_bundle`); a few resolve-time
ones run in `crates/hale-types/src/resolve.rs`; cell slot-of-origin is
a codegen-time check. Each entry names the enforcing pass.

## Concurrency & placement safety

The bus + cooperative-pool model is the substrate; these checks keep a
program's placement coherent with how the runtime dispatches.

| Check | Catches | Severity | Enforced by |
|---|---|---|---|
| **Single-threaded-method invariant** | a *direct* cross-pool method call (`self.field.method()` where `field` is placed on a different pool) — it would run the callee's method on the wrong thread | error | `check_placement_single_thread` |
| **Dead bus receiver** | a non-`main` cooperative locus that subscribes to the bus *and* makes a blocking call in `run()` — the blocking call monopolizes the pool thread so the dispatch never delivers and its handlers never fire | error | `check_cooperative_pool_blocking` |
| **Blocking call on a cooperative pool** | a blocking `run()` (`recv`/`accept`, a stdin read, a file read or write, an `http` request, `process::run`) on a pool that isn't `where async_io` — it holds the pool's OS thread and stalls co-scheduled loci. Follows the call graph: blocking reached through a helper fn or `self.method` is flagged too | warning | `check_cooperative_pool_blocking` |
| **Cooperative pool starvation** | two or more loci on one cooperative pool (not `where async_io`) whose `run()` bodies statically never return (terminal `while` with no exit — `while true`, `while !self.draining`, or a never-assigned Bool flag) — the pool runs each `run()` to completion in birth order, so the later `run()` bodies never start. Covers fields with no placement entry (they default to pool `main`) and the main locus's own `run()`, which begins only after params-init | warning | `check_pool_starvation` |
| **Nested long-running child** | a non-`main` locus with a `run()` body of its own holding a params field of a locus type whose `run()` is long-running (a body of its own, whether or not it returns: `spec/runtime.md` § Typecheck enforcement) — the canonical fix is hoisting it to a `main` sibling with its own placement | error | `check_nested_long_running_child` |
| **Unowned subscriber locus** | a bus-subscribing locus instantiated inside another locus's bus handler with no accepting ancestor in the ownership graph on every construction path of the handler's locus (the paths the placement table records, `fn main`'s included; a hole proves no owner) — it dissolves when the handler returns, so its subscription can never fire; judged by declaration identity, and silent where the graph cannot decide (`spec/semantics.md` type-check rule 20; overridable with `--allow-unowned-subscriber`) | error | `check_unowned_subscriber_locus` |
| **Pinned placement in a loop** | a locus whose `placement { }` pins a field, instantiated inside a loop body — the pinned thread's join record is one slot per instantiation site, so every iteration but the last is orphaned with its arena live. A loop that *calls a fn* holding the literal is fine (each call joins its own thread) | error | `lowering_laws::pinned_root_in_a_loop` |
| **Unconsumed placement entry** | a `placement { }` entry whose field is initialised by anything but a locus literal (a factory call, a conditional, a reference to an instance built elsewhere) — the entry rides an override the next literal takes, so nothing consumes it and the stated placement is silently dropped. Checked against the init at the instantiation site when the literal supplies one, and the `params` default otherwise | error | `lowering_laws::placement_entry_consumed` |

The dead-receiver error is deliberately **direct-call-only** (its
call-graph surface is not widened), while the blocking *warning* is
interprocedural — the high-stakes diagnostic stays precise. See
`spec/semantics.md` type-check rules 7–8 and
`docs/src/services/concurrency.md`.

**The warning's horizon.** The helpers that block are read off the
effect rows: a fn blocks when its own `block` leaf holds the worker
(below), or when any fn it calls blocks, transitively over the rows'
resolved call targets — a
qualified cross-seed call, a stdlib body behind a handle method and
another locus's method included. The `run()` walk consults that set at
two call shapes only: a bare call `pump()` (a free fn) and
`self.pump()` (a method of the locus's own). A handle method or a
`self.field.method()` hop written in `run()` itself is not looked at;
the same call inside a helper that `run()` calls makes the helper
block.

**What counts as "blocking" for both** is the effects registry's
`block` classification — the same rows the effect assertions and the
`.hale.effects` manifest read (`stdlib_surface::SURFACES`) — and not a
list kept beside it. So `io::stdin::*`, `io::file::read_line`, every
`io::fs` call that reaches the file system (all but `extension`, GH #2032),
`io::udp::recv*`, `std::http::*`, `tcp::connect` / `accept_one`,
`tls::connect` / `upgrade` and `process::read_stdout` /
`read_stderr` are blocking leaves here because they are `block` rows
there; classifying a new stdlib leaf `block` puts it in this lint the
same day.

One `block` row is carved out, because on a cooperative pool it does
not hold the worker for the wait: **`std::time::sleep`**, which the
lowering chunks into ≤100 ms slices and drains the pool's bus queue
between them. That slicing is what makes "handlers plus a
`time::sleep` loop" the prescribed event-driven shape — the shape
both diagnostics above name as the fix — so counting it would have
the lint flag its own advice.

This is a *different* subtraction from the async_io park exemption
below (`ASYNC_IO_PARKING`, GH #791). That one is the async_io-pool
rule: those leaves swap the coro out, which needs the pool's event
loop. `check_cooperative_pool_blocking` never looks at an async_io
placement — it skips the entry on the `where async_io` constraint
before reading a single call — so on every placement it does look at,
a park-capable leaf takes its blocking path and really does hold the
thread.

### Conditional ownership guarantees

`lean/HaleCore/Language/Handles.lean` and `Ownership.lean` prove two language laws using
the instance and domain identities of the application model. Run
`lake build` in `lean/HaleCore` to check the proofs and their controls.
The `Language` target checks the laws separately. Packages for linked
record methods embed the handle and byte ownership rules. Neither
language law changes a claim verdict.

**Arena lifetime.** In `HaleCore.Ownership`, an arena is an instance
paired with its generation (the count of its births in `Config.used`).
`Held P c i r` describes the provenance of a handle to arena `r` held by
instance `i` in a reachable configuration `c` of the program `P`.

- A fresh allocation or a deep copy starts in the live holder's current
  arena. A raw loan goes from a live owner to a live child along
  `Config.owns`, which includes arranged and spawned instances.
- A handle carries across one `Trans` step if its holder survives. The
  teardown rule requires each direct child to be dead first. Induction
  on the loan chain therefore keeps every issuing owner alive.
- `arena_lifetime` proves that the handle still names the current, live
  generation. `teardown_retires`, `Retired.step` and `Retired.no_handle`
  exclude old handles even after rebirth at the same instance index.
  A running frame alone confers no access. `delivery_copy` shows that
  delivery to an instance admits a fresh receiver copy even when the
  publisher has since been torn down.

Applying this result requires the source projection and lowering to
preserve provenance at every dereference. A transfer must preserve the
loan chain or copy into live destination storage, including nested data.
The queue must own its payload independently of the sender. The runtime
must keep each arena mapped until its modeled teardown and drain or
cancel users before reclamation. The result concerns arena lifetime.
Individual allocation bounds, early recycling within a live arena,
unmodeled reparenting and the physical implementation of copies require
separate evidence.

**Race freedom.** `race_free` concerns a trace of ordinary memory
accesses. Two distinct events race if they access the same byte, at
least one writes and neither happens before the other. `Before` is the
transitive closure of order within each domain and synchronization
edges. The proof requires both of the following.

- `Model.placements` together with the runtime placements of spawned
  instances give each accessing instance exactly one execution domain.
  Its accesses occur there. Each domain is serial and event positions
  are unique within it.
- Every byte's history covers **all** accesses in the trace, including
  initialization, reads by a recipient and any reuse of that address.
  Within an interval one instance owns the byte or all accesses are
  reads. Every access follows acquisition and precedes release. Release
  happens before the next acquisition. Distinct mutable copies have
  disjoint storage. Multiple readers can share a frozen message.

Under these conditions, conflicting accesses in one interval run in
domain order. Across intervals the handoffs order them transitively.
Removing synchronization between a publisher's write and another
domain's read gives a checked counterexample.

The projection must account for aliases and every overlapping byte. The
runtime must implement the stated serial order and supply genuine
synchronization edges, including publication and completion before
reuse. A placement check alone leaves these obligations open. For
example, the cross-pool check in `types.md` § Single-threaded-method
invariant permits inline scalar stores and field reads. Shared forms,
foreign code and runtime internals need their own evidence wherever
the premises do not cover them.

**The cross-thread ring.** `lean/HaleCore/Language/Ring.lean` supplies
that history for one runtime structure: the cells of the bounded ring
that carries messages to a pool or a pinned thread (`lotus_mpsc_ring`).
The model is an interleaving of the ring's steps. A producer reads a
slot's sequence number, wins a position with a compare-and-swap on the
producers' cursor, writes the cell and stores the sequence to publish
it. The one consumer reads the sequence of the slot at its cursor,
reads the cell and stores the sequence to free the slot for the next
lap. `cell_history` proves that in every reachable state the accesses
to a cell form a `History`, each hold by one actor on one domain and
each handed to the next through a store of the sequence number and the
load that reads it. `cell_race_free` follows from `History.safe`: no
two accesses to a cell race, whatever the interleaving.

The premises are these. A load of a sequence number synchronizes with
the store whose value it takes, which is what a release store and an
acquire load give. Each actor is placed on the domain it runs on, and
an instance runs on one domain. The ring has at least two slots. With
one, a published cell and a free slot carry the same sequence number,
and a control reaches the state in which a second producer would win a
cell that is full. The runtime's rings have at least 64.

This is a theorem about the algorithm and not about the linked code.
Nothing checks that the compiled routines take these steps and no
others on a cell. The consumer's cursor is its own, so its update is
folded into the release. Positions are unbounded in the model, where
the runtime's are 64-bit. The ring's creation and its teardown, the
bytes a cell points at, the spill queue behind a full ring and main's
queue, which is under a mutex, are not modelled.

## Bus-graph property checks

The bus topology is a typed directed graph in the source; these walk
it. (GitHub issue #18 item 4.)

| Check | Catches | Severity | Enforced by |
|---|---|---|---|
| **Orphan topic / subject** | a declared `topic` or literal subject wired to only one end — published with no subscriber, subscribed with no publisher, or used by neither. Published with no subscriber is answered by a `count subscribers(topic T)` claim in force whose range admits zero (`== 0`, `<= N`, `>= 0`), the program's own or an imported library's top-level one, which is judged as a claim (GH #2207; spec/semantics.md rule 9) | warning | `check_bus_graph` |
| **Queued bus cycle** | a publish→subscribe→publish loop spanning ≥2 loci, or an *unconditional* one within one locus with a send the intra-locus rewrite leaves on the bus — the cell hops via the cooperative queue and can spin / livelock | warning | `check_bus_cycles` |
| **Intra-locus re-entrant cycle** | an *unconditional* self-republish loop within one locus whose every send the intra-locus rewrite turns into a direct synchronous call — it recurses on one thread without bound (stack overflow) | error | `check_bus_cycles` |
| **Bus backpressure** | a publish inside an unbounded `while true` loop with no flow-control or exit point (`yield` / `sleep`/`tick` / an input-pacing blocking call / `break`/`return`) — floods the bus without bound | warning | `check_bus_backpressure` |
| **Subject type-mismatch** | two sites on the same literal subject string declaring different `of type` payloads — a subscriber would decode the wrong type | error | `check_bus_subject_types` |
| **Routing-key fallback rules** | an `on_unmatched: fallback` topic with no `where key == _` subscriber, or a `where key == _` filter on a non-fallback topic | error | `check_phase3_fallback_subscribers` |
| **Topic parent-chain cycle** | a topic hierarchy that loops (`topic A : B; topic B : A`) | error | `finalize_topic_chain` (resolve) |

Orphan detection is **closed-world gated** (it runs only when a `main`
locus is present), and suppressed by transport bindings, `**` wildcard
coverage, cross-seed (`alias::Topic`) references, and self-pub/sub —
so library seeds and external peers aren't falsely flagged. The
intra-locus cycle error counts only *unconditional* sends as edges: a
self-republish guarded by `if`/`match`/loop is a terminating state
machine, not unbounded recursion, and is left alone. The orphan,
cycle and dead-receiver checks read one bus graph
(`build_bus_graph`): its subjects compared by wire subject, its
edges keyed by the declaration that wrote the handler, and a subject
it cannot resolve recorded as a hole that no check fires on. See
`spec/semantics.md` type-check rules 7, 9 and 10.

The backpressure check's "input-pacing blocking call" is the *same*
leaf set as the pool-blocking lint above — the registry's `block`
rows minus `std::time::sleep`, which it counts separately as a
throttle along with `std::time::tick`. So a `while true { let line =
std::io::stdin::read_line(); … <- … }` loop is paced by its input and
is not flagged, on the same footing as a loop driven by a blocking
`recv`.

## Claims — domain requirements as checked sentences (GH #382, phase 1)

Bundle-level, **named** sentences over the program graph, declared in
the main locus and evaluated in `hale check` as **errors** — never
advisories (an advisory claim reads as law and doesn't bind, the #354
fail-open shape). The motivating property is multi-tenant isolation:
"no path from domain A to domain B" as one declaration with a name a
contract can cite, instead of per-fn `@effects` contracts scattered
across every position with completeness by hope.

```
group delta_wing = { delta::*, DeltaStore };
group gamma_wing = { gamma::Research };

main locus Org {
    params { ... }
    claims {
        iso_dg: forbid reaches(delta_wing, gamma_wing);
        iso_calls: forbid reaches(delta_wing, gamma_wing) via { calls };
        no_spend: forbid reaches(gamma_wing, effects(money));
    }
}
```

- **Groups are declared vocabulary, never patterns.** A `group` names
  a set of declared program elements (loci, methods, free fns, imported
  decls). An unknown member is an **error, not an empty set** — the
  misspelt-effect-class lesson applied at the group layer — with a
  did-you-mean. An empty group is a **vacuity error** unless it opts
  out with `may_be_empty`: a `forbid` trivially satisfied by an empty
  quantification domain is a fail-open wearing formal clothing. The
  only glob is `alias::*` — trailing-only enumeration of an imported
  seed's decl set via the same rename table codegen resolves
  `alias::Name` through, deliberately mirroring the trailing-`**`
  rule for bus subjects. Qualified members (`alias::Name`)
  canonicalize at the mangle stage (#334's path), never by
  name-suffix matching.
  `Owner::method` selects one method of a declared locus.
  `alias::Owner::method` resolves the complete receiver path first.
  The seed declaring the group must itself import that alias. This
  applies equally to a member, an exclusion and a glob. A local name
  cannot authorize lookup through a dependency's alias.
  A two-segment imported declaration retains its existing meaning.
  Missing owners, undeclared methods and lifecycle hooks cannot supply
  method subjects. A missing local owner remains unresolved when
  another seed imports the group.
  A bare member must name a locus or free function of the seed
  declaring the group. Its files share a namespace. An importer
  cannot supply a missing member, even for a group marked
  `may_be_empty` or one with other valid members. The same rule
  applies to groups a policy seed declares. A constitution can
  leave a group for the adopter to declare (§ Groups are not implied).
  Inside a member list or an exclusion, `program` names an ordinary
  declaration. As a group operand it names the built-in group.
- **A group may be a set difference** (F.69, GH #2223): `group g =
  base except { … };`, where the base is the built-in `program` or a
  declared group that is itself no difference, and each exclusion is a
  declaration (any member form but `role`) or a declared group, whose
  members are all subtracted. The result is a group in every respect:
  it stands wherever a group operand goes, and it is judged for vacuity
  as any group is. Every exclusion must name members of the base — an
  exclusion the base lacks is an error, never a no-op, since an
  exclusion that removes nothing is a misspelling or a stale law and
  would silently widen the group the law reads. Membership is judged
  against the base as declared, so two exclusions may share a member:
  the result is the base less their union. A locus excluded takes its
  methods with it, the handlers a base's `role` member holds among
  them, whether the locus is named or excluded through a group that
  holds it; a base's role handlers no exclusion names stay members.
  Handlers subtracted through a group of the role, from a base that
  also holds their locus, leave the difference's function set while the
  locus stays a member at the locus grain: every expansion of a group
  to its functions takes a difference's excluded functions out again,
  so a kept locus never puts them back (an `only edges` destination
  included). An
  exclusion group whose own selection is refused (a member that does
  not resolve, a duplicate, an empty group) leaves the difference
  undefined, so the difference is refused and no law over it is
  judged. A
  difference's name is declared once, as any group's: a second
  declaration of it, difference or not, is the duplicate-name error,
  and no law over the name is judged. A difference an imported seed
  declares keeps that seed's vocabulary: its base and exclusions name
  that seed's groups and declarations, never an importer's of the same
  name — a base or exclusion the seed itself cannot answer stays
  unknown, whatever the importer declares — and an imported
  application's `program except { … }` starts
  from that application's own declarations, as its clauses read
  `program` (GH #2217). A difference that
  leaves nothing is the vacuity error unless `may_be_empty`; a
  difference of a difference is refused (fold the exclusions into one
  declaration), as is `{ … } except { … }` (name the base), a stdlib
  module on either side (its bodies are absorbed interiors, not
  declarations) and a `role` exclusion (handler methods, not
  declarations). The model records the authored structure
  (`Group.base`, `group_exclusions`, the `Base`/`Except` selector rows)
  beside the resolved members, and the generated Lean package re-checks
  the subtraction (§ Claims as theorems, `groupDefs`). This is the
  form for "program minus a few declarations": `forbid reaches(program,
  effects(stdio)) avoiding cli` is refused as an overlap (a masked
  source drops roots), where `group server_path = program except {
  cli, main };` and `forbid reaches(server_path, effects(stdio))` say
  what is meant. A difference may also be written where a claim form
  takes a group operand (`forbid reaches(program except { cli, main },
  effects(stdio))`, `require sealed(all wide except { narrow })`): the
  parser declares it as a group of the program — one per distinct
  spelling, under a name no source can write — and the operand names
  it, so every later stage, the model's rows and the package's
  `groupDefs` included, reads one group kind. An inline difference is
  a group of the seed that wrote it in every other way: imported, its
  name is mangled as any declaration's is, so two seeds' same-spelled
  sets are two groups, and an imported application's `program except
  { … }` starts from that application's declarations, as the declared
  form does. Its diagnostics spell the set as written, an imported
  one's under its alias (`app::program except { quiet }`).
- **`forbid reaches(SRC, DST)`** — absence under closure: no path
  from any element of SRC to any element of DST. After `during` selects
  roots and `avoiding` removes vertices, a root in DST already violates
  the claim. This zero-length path needs no edge of the selected
  kinds. A gate overlapping an authored endpoint is invalid even
  before the walk. Evaluation is
  fn-grained: a locus member projects to all of its methods and
  lifecycle hooks, which only ever *adds* sources and
  sinks (the conservative direction). Edges are the resolved call
  graph (stdlib bodies merged, handle-method calls resolved), the
  construction a locus literal runs, and the
  declared bus graph (a publish site composes with every subscriber
  of its subject, wildcard subscribers included, and with the `send`
  of the adapter the main locus binds its subject to). The walk compares
  wire patterns. For example, publishing a topic named `Tide` on
  `buoy.north` reaches a `buoy.**` subscription. A literal subscription
  to `"Tide"` alone does not receive that publication. A publish inside a
  stdlib body composes the same way, with the program's subscribers and
  with every stdlib subscriber the program instantiates (2026-10-19:
  `Logger.info` → `log.**` → `StdoutSink::on_event` → `println` is a
  path; the walk used to stop at the logger's publish, and a `forbid`
  over a program that only logged held). The program's own publish
  reaches a stdlib subscriber the program builds the same way, as a bus
  step from the publish (`App::run -(publishes "log.app")->
  std::log::StdoutSink::on_event`). A stdlib subscriber the program
  never builds receives nothing and is no path. A computed subject inside a
  stdlib body, bounded by its locus's declared `**` patterns, composes
  with every subscriber whose subscription overlaps one; an unbounded
  one fails closed. A publish through a local binding
  (`let s = "x." + k; s <- v`) is a computed subject, never a topic
  named after the binding. `via { calls }` /
  `via { bus }` restricts which relations compose; the default is
  the **full composition** — more edges, conservative. `bus`
  composes publish sites in the visited fn's own body; the default
  (with `calls`) is the sound transitive closure.
- **A locus literal is a step** (GH #2220): building a locus runs
  its `params` defaults (the literals they build among them), its
  `birth_check`, its `birth` and `run`, and, when it goes, its `drain`
  and `dissolve`, none of which a call edge of the building body
  names. A walk takes the literal as a step to a vertex of its own,
  spelled as the literal is written, whose edges are those: `forbid
  reaches(f, effects(env))` over `fn f() { let r = Reads { }; }` is
  violated with `` `f` -> `Reads { }` -> `Reads::birth` `` when
  `Reads`'s `birth` reads the environment. A literal of an imported
  seed's locus, or of a stdlib one (`std::http::BodyReader { … }`), is
  the same step. (A literal used to add no edge, so a fn that built a
  locus whose `birth` read a vault held a claim forbidding it.) The
  build also runs the `accept` of the owner the child bubbles to, a
  step of the same vertex (GH #2238): the enclosing locus's when it
  accepts the child (innermost wins), otherwise that of each locus
  whose `accept` admits it, of which one build runs at most one. A
  stdlib locus's `params` defaults are not read.
- **Every judgment of what a fn does takes the step** (GH #2238): a
  fn's inferred effects — an `@effects` certificate (`none:`, `only:`,
  `recursion`), the `.hale.effects` manifest's `does={…}`, the
  topology artifact's `effects` map — include what its literals'
  builds do, and `bound` counts what they carry: `@effects(none:
  {env})` on `fn f() { let r = Reads { }; }` is violated through
  `Reads::birth`, and a literal inside a loop whose build carries the
  class is a loop-nested carrier. The owners' `accept`s are
  alternatives, so `bound` takes their max, as at a dispatch. (They
  used to follow calls alone: a certificate held over a fn whose only
  statement built a locus whose `birth` read the environment, and
  `bound` counted none of a build's carriers.) The topology artifact
  records the step itself in no relation.
- **A bound publish is a step to its adapter's `send`** (GH #2256): a
  publish on a subject the main locus binds to an adapter (`bindings {
  Pinged: Out { }; }`, a hub's stream among them) is handed to the
  adapter's `send` (`std::bus::Adapter`), which the runtime calls for
  every publish on the subject, as it calls a subscriber's handler. A
  walk takes the publish as a bus step to that `send`: `forbid
  reaches(pinger, bad)` over `fn ping() { Pinged <- Ping { n: 1 }; }`
  is violated with `` `Pinger::ping` -(publishes "Pinged")->
  `Out::send` -> `forbidden` `` when `Out::send` calls `forbidden`, and
  `via { bus }` alone reaches the `send`. A publish inside a stdlib body
  on the bound wire is the same step (`Logger::emit -(publishes
  "log.**")-> Out::send` for a topic bound with `subject: "log.app"`:
  a computed subject reaches every adapter bound to a subject its
  declared pattern admits), and so is an imported seed's adapter
  (`sink::Out { }`). The publish is matched to the binding by wire
  subject, whoever wrote it, as the runtime matches it: a publish is
  handed to the adapter bound to exactly its subject, so a binding
  whose subject is a pattern (`subject: "ping.**"`) takes no concrete
  publish. `bound` counts what the `send`
  carries, an `only edges` law takes the publish as an edge into
  the adapter's locus, granted by `publish Pinged;`, and a `depends:`
  set climbs through it: the bound subject is an upstream of the
  adapter's locus, as a subscription is of its handler's. (No edge was
  added for the binding: a claim whose only path ran through the
  adapter held while every publish ran it.) An imported main's
  `bindings` bind nothing in the importing program, so its publishes
  take no step there, except in that main's own clauses, which are
  judged in its own world (GH #2217), where they bind: a test importing
  an application whose bound adapter breaks its law still fails it.
  `causes:` already reads an adapter-bound subject as an opaque
  boundary (`uncertified`); a fn's inferred effects follow no bus step,
  this one included.
- **The built-in group `program`** (2026-10-19, for the
  standard-practices pack, #1591): every fn-bearing declaration (locus,
  free fn) of the closing entrypoint's own seed, and none of an
  imported seed's. It needs no declaration and resolves in the world
  that evaluates the clause, so a constitution naming it reads each
  adopting entrypoint's own declarations; an imported main's clause
  reads that main's seed's (§ Constitutions, GH #2217). A program declaring a group
  named `program` is an error: a second meaning under the name would
  change every law that cites it.
- **A stdlib module as a member** (same date): `std::m::*` names every
  fn-bearing declaration of the stdlib seed files that declare one of
  `std::m`'s public names, file-private helpers included (`std::log::*`
  is the whole of `log.hl`). A file appended only to a program that
  names what it declares (`io_tcp_listener.hl`, `http_read.hl`) is such
  a file too (GH #2218: `std::io::tcp::*` left out
  `std::io::tcp::Listener`, so a target naming it held over a locus that
  accepted on one, and a gate naming `std::http::*` did not mask
  `std::http::BodyReader`). A namespace the stdlib does not declare in
  Hale source is refused with a did-you-mean. Its bodies are stdlib
  interiors of the walk, absorbed or, for an appended file, merged into
  the program, so a group holding one
  may stand only as a `forbid reaches` target (a walk entering one of
  its bodies hits) or an `avoiding` gate (a walk never enters one); in
  any other position it is refused. An appended file's bodies are among
  `program`'s roots, which no author named, so a gate over their module
  masks them there and is no overlap with `program`. `avoiding std::m::*` writes the gate
  inline: the implicit group of that one member, named by its
  spelling. The structured-logs law,
  `forbid reaches(program, effects(stdio)) avoiding std::log::*`, so
  means **no terminal write that bypasses `std::log`'s sinks**: a
  program that publishes a `std::log::LogEvent` to `log.**` itself is
  logging through a sink, and holds it.
- **A stdlib path call enters its module** (GH #2219): a call written
  as a path, `std::m::f(…)`, enters `std::m` whether the stdlib lowers
  `f` natively or through a Hale body, in a program's body or a stdlib
  body's: `std::http::*` as a target is reached by `std::http::get`
  (`` `fetch` -> `std::http::get` ``), as `std::process::*` is by
  `std::process::run`, and a gate naming the module is a step the walk
  does not take. The call's own effects, the effect frontier's
  classification of it, are its vertex's, not its caller's (GH #2239):
  `forbid reaches(fetch, effects(syscall))` over a fn whose only
  effect is `std::http::get` is violated with `` `fetch` ->
  `std::http::get` ``, and `avoiding std::http::*` masks them as it
  masks a call on the module's loci, so the gated claim holds. (A path
  call used to be a leaf of its caller only, so a target naming its
  module held over it; and its effects stayed the caller's after it
  entered its module, so a gate over the module masked none of them.)
  A fn's inferred effects (`@effects`, the manifest) still count the
  call's, as everything the fn does.
- **`effects(<class>)`** in target position: the declared carriers
  of an effect class (an `@effects(is: {…})` frontier entry or a
  classified leaf), composed-class masks included. An undeclared
  class in claim position is an error with a did-you-mean.
- **Witnesses.** A violation renders a minimal countermodel path in
  author spelling — `` `delta::Triage::on_task` -(publishes
  "org.metrics")-> `gamma::Research::on_metric` `` — cross-seed
  symbols demangled. One witness per claim (the minimal
  countermodel, not an enumeration). **Provenance** (#392): the
  witness also says where to edit, as secondary diagnostics in the
  effect system's root + leaf shape — the callsite that crosses the
  boundary (or the publish site and the subscription decl for a bus
  hop) and the forbidden destination's declaration. Spans are
  emitted only for bundle decls: stdlib bodies parse in their own
  offset space, and a span from there attributed to a bundle file
  would name the wrong source, so a stdlib-interior hop renders by
  name alone.
- **Unknown ⇒ violation.** An indirect call (#353) no function value
  of the program can be, or a computed publish subject, on a path
  from a `forbid` source cannot be certified and is reported as a
  violation, exactly as `@no_syscall` treats the same shapes. (A
  call through a local bound by `let` to a fn name or path is not
  indirect: the graph follows the binding through the body's scopes,
  and `let f = pid; f()` is a call of `pid`. A reassigned binding is
  not followed, and one a `while` or `for` loop reassigns is not
  followed anywhere in the loop or after it; a call through one, like
  a call through a function-typed parameter, reaches the program's
  function values of its type — § Default-on & opt-in analyses, "An
  indirect call reaches the program's function values".) And
  the **unresolved-callee backstop**: EVERY method call on a
  receiver neither the summarizer nor the check types fails closed
  in any judgment that traverses calls. The summarizer types a
  receiver from the syntax (a local, `self`, a field chain, a locus
  literal, a call of a program fn); where it cannot (a stdlib call's
  result, an `or`-unwrapped call, a branch value, an array's element),
  the type the check gave the receiver answers (GH #2228: the check
  records it per method call, by the callee's span, as a locus's or an
  interface's name, and a receiver typed two ways answers neither). A
  receiver of an interface type dispatches to the conformers, as a
  typed interface value does. Without the backstop,
  `forbid reaches(A, B)` certified while the forbidden path
  executed (found by the #382 soundness audit), and a name-keyed
  version was still blind to WRAPPERS reaching the target
  transitively (found by the follow-up review). No name comparison
  is sound; the edge itself is the uncertainty, and the artifact
  records it (`untyped_receiver_call:<callee>`) inside the hashed
  model half. Synthesized form/builtin methods (`counts.set`)
  carry a known receiver type and are exempt. A receiver the
  summarizer types is typed as the checker types it: a literal of an
  imported seed's locus (`dep::Conn { }`), and a body's annotation
  naming one (`let c: dep::Conn`, `let cs: [dep::Conn; 2]`), are read
  through the bundle's import renames, so `c.query(1)` is a call of
  `dep::Conn::query` (GH #2216: the walk typed the literal by its last
  segment, `Conn`, a name nothing in the bundle carries, so the call
  resolved nowhere and recorded no unknown, and `forbid reaches` held
  while the call ran). The rule is one
  shared predicate applied by every judgment that traverses calls
  — claims, effect inference, effect certificates, `@budget`, and
  the quantitative dims — so fn-level certificates and
  bundle-level claims always agree (#392 closed the `@budget`
  guard, which had the message but not the test).
- **Interface dispatch fans out.** A method call on an
  interface-typed value (`route.handler.handle(ctx)` — the stdlib
  router's own shape) is resolved by closed-world enumeration
  (#392): the summarizer fans the one written edge out to every
  conforming locus. Conformance here is structural name + arity
  over the declarations — a superset of the checker's typed
  conformance, safe because over-approximation only adds edges.
  Reachability and effect judgments walk every alternative;
  counting judgments (`bound`, `@budget`, the quantitative dims)
  take the **max** over the alternatives of one dispatch site,
  because one invocation dispatches to exactly one target — a sum
  would count phantom calls no execution performs. An interface NO
  locus conforms to has no values in a closed world (an interface
  value only arises by coercing a conformer), so its call sites
  are dead: they contribute nothing to any judgment, and the
  artifact records each (`uninhabited_interface_call:<iface>.<callee>`)
  inside the hashed model half so a conformer appearing later
  changes `shape_hash`. A call through a *field* of interface
  type narrows the fan-out to the impls the program stores into
  that field (GH #540): every `Locus { field: Impl { } }` literal at
  any instantiation site (a parameter default, a struct field
  default and a closure assertion included: each is built where its
  fn is called, so it is read as a site), and the default literal when some literal
  of the locus omits the field (or none is seen), intersected with
  the conformers. Only a struct literal of a locus narrows. A write
  the pre-pass cannot name — a literal field value that is a
  parameter, a call result, a local or a conditional, a default
  that is not a literal, or any assignment to a field of that name
  (the receiver is untyped, so it counts for every locus with such
  a field) — keeps every conformer. A literal of an imported seed's
  locus (`alias::Name { }`) is read through the bundle's import
  renames, and a bundle that closes no world (it declares no `main
  locus`) narrows nothing: a library's loci are built by whoever
  imports it, in literals the library's own check never reads.
  Slots of standard-library loci, and interface-typed
  parameters, locals and results, are never narrowed.
- **Placement.** `claims { }` is only legal inside `main locus`
  (parse error elsewhere): main is the closed-world gate, so
  bundle-wide claims cannot be evaluated anywhere earlier, and
  one-main-per-bundle makes the claims root unique. Claim names are
  the contract-of-record and must be unique.

The remaining verbs (#382 phases 2–5):

- **`only edges A -> B { publish T; subscribe T; }`** — isolation
  with an exhaustive grant enumeration: every DIRECT edge from A to
  B must match a granted line, and every un-granted edge is
  reported (the grant list is the review surface, so the full diff
  matters). `publish T` and `subscribe T` admit the same bus edge —
  the verb names which end's declaration is the reviewable line.
  A grant requires the sender's declared topic identity. A literal
  publication has no grant even when its address equals the topic's
  name or wire. Call edges are never grantable: a direct call across the boundary
  is always an un-granted edge. Transitive paths through third
  parties are `forbid reaches` territory; a subscriber outside B
  (the `log.**` sink shape) is not an A→B edge and needs no grant.
- **`bound C <= N on paths from G`** — `@budget`'s per-call
  semiring behind a claims surface: total sites of user class C
  reachable per invocation (a call-tree SUM, exactly
  `@budget(C = N)`'s semantics — two calls to a carrier are two
  sites). A recursion that carries a site (the subtree of the function
  it returns to counts one), a loop-nested carrier, an indirect call,
  or a computed publish subject is unbounded and violates. A recursion
  or a loop that carries no site repeats zero (`loop x 0 = 0`), so a
  recursion the walk meets on the way, the api runtime's
  `Router::handle` among them, decides nothing by itself (GH #2264).
  The walk counts each matching subscription, including multiple
  registrations of one handler. The witness carries the count and a
  representative chain. Built-ins
  keep their `@budget` spellings.
- **`require subscribes|publishes(some G, topic T)`** — existence
  over the DECLARED bus ends (the `bus { }` blocks — "wired" is a
  declaration property).
- **`require attributed(all C)`** (GH #436) — every user fn that
  **directly** performs an operation of built-in class `C` carries at
  least one **user-declared** effect class. `require attributed(all
  syscall)` says every place the program touches the OS names a
  purpose.

  **Orthogonal to interposition.** `forbid reaches(app,
  effects(syscall)) avoiding gate` constrains WHERE a boundary is
  crossed and says nothing about what any crossing is FOR; this
  constrains attribution and says nothing about location. Neither
  implies the other: all I/O can funnel through one
  `write(path, bytes)` everyone calls for everything (interposed,
  unattributed), or forty loci can each touch the OS while every one
  names its purpose (attributed, un-interposed). A hybrid wants both.

  It is a universal over the whole closed world, where `avoiding` is
  scoped to a group — so a locus outside the group, including one
  added later, is covered without editing the claim.

  A **direct site** is: a classified frontier path call, an `@ffi`
  declaration (the declaration itself, not its caller — it is the
  application-owned boundary and can carry the purpose), a resolved
  callee the author does not own whose effects include the class, a
  syntactic site (publish, allocation), or the fn's own
  `@effects(is: {C})`. That last covers a method that declares itself
  a carrier and calls nothing classified — the shape a privileged
  operation takes. A built-in in `is:` establishes that the operation
  exists; it is not its purpose, so a user class is still required.

  An **indirect or opaque call** the checker cannot resolve leaves
  the claim `uncertified` unless the enclosing fn already names a
  purpose — the same refusal-to-certify posture as the rest of the
  stack.

  **DIRECT, not transitive**, and that is load-bearing: transitively,
  every caller downstream of one attributed fn inherits the label and
  passes, which would make the claim nearly vacuous. The attribution
  point is the first **application-owned** fn crossing out — a
  frontier path call, an `@ffi` declaration, or a Hale-source stdlib
  body whose own effects include the class. An ordinary application
  callee is judged on its own row instead, which is what keeps this
  direct. Attaching only to frontier path calls would have made
  coverage depend on whether an API happens to be a path call or a
  stdlib locus method — not a stable boundary to hang a security
  claim on. A built-in in
  `is:` does not count — it restates what the compiler already
  infers, and the claim asks for a purpose the author supplied. The
  class must be a built-in; a user class there would be trivially
  true while reading like a contract.

- **`require sealed(all G)`** (GH #436) — every locus in `G` is
  declared `@sealed`. A **universal** over the group's members, which
  is why the quantifier is `all` rather than the `some` the other
  `require` forms take: those ask whether an endpoint exists
  anywhere, this asks whether every member holds. Reports every
  unsealed member in one diagnostic — a baseline is adopted once and
  the reader wants the whole list. Without it, sealing is per-locus
  discipline, and one unsealed member of a vault group is the whole
  hole.
- **`require listens(all G, loopback)`** (F.69, GH #2227) — every
  listener a member of `G` builds binds a compile-time constant address
  in the class. A **listener** is a site in a declaration's own code
  that builds a listening transport: a `std::http::Server`, a
  `std::io::tcp::Listener` or `Acceptor`, a `std::io::udp::Reader`, a
  `std::io::udp::bind` call, or the transport of an `api::serve` site
  (an `http::Rpc`, `mcp::Rpc` or `grpc::Rpc` `bind:`, a `ws::Hub` or
  `udp::Hub` `bind:`, a `unix::Rpc` `path:`). Its **address** is the
  `host` (`addr`) field, the host half of a `bind:` as the api runtime
  reads it (the text before the last colon; `127.0.0.1` when there is
  none), or the Unix socket `path` when one is set; a field the literal
  leaves out is the standard library's default (`127.0.0.1` for the
  http and tcp listeners, `0.0.0.0` for the udp reader). It is
  **constant** when it is a string literal or a `const` of one (a
  locus's or the program's, an imported seed's through its alias; a
  local or a parameter in scope of the same name is that binding, not
  the const, as the snapshot's use resolution says); anything else — a parameter (`self.host`), a local, an argument, a
  call's result, an expression — is not, and the claim is
  `uncertified`, never held, naming the listener and why ("`Api` builds
  `std::http::Server` with an address that is not constant here: it
  reads `self.host`"): a program that wants a configurable bind address
  has to say so in its law. `loopback` names `127.0.0.0/8`, `::1` (and
  the IPv4-mapped form of either), `localhost`, and every Unix socket
  path; it is the one address class, and the parser names it when
  another word is written. A constant address outside the class is
  `violated`, every such listener named with its value (`` `Wide::birth`
  builds `std::io::tcp::Listener` bound to `0.0.0.0` ``), with the site
  as a related location; a known violation outranks an unproven
  address. A **universal** over the group's listeners, hence `all`: a
  member that builds none satisfies it, which is what the second law of
  the issue needs — `require listens(all program except { api_surface,
  main }, loopback)` says everything but the api listens on loopback or
  not at all. A listener's **owner** is the function whose body holds
  the site (a method, a hook, a free fn — the group's function-grain
  membership, as `forbid reaches` reads it), or the locus itself for a
  site in a `params` default or another member no function owns; a
  listener the serve expansion adds to the main locus is the main
  locus's, at the serve site's address. A standard-library body
  appended to the program binds sockets of its own, but as an interior
  of the program's sites, not a declaration, and is never a row. The
  model records every site as a `listens` row (owner, transport,
  address or `Unknown` with its reason) — complete by construction, an
  unknown address a row and never a hole — the topology artifact's
  unhashed `listens` section (schema 1.23) states them, and the
  generated Lean package re-checks the universal over the stated rows
  (§ Claims as theorems, `requireListens`).
- **`forbid builds(G, T { f, … })`** (F.69, GH #2224) — no
  construction site a body of `G` reaches sets a named field of `T`. A
  **construction site** is a literal `T { f: … }`, by the explicit fields
  it writes, or a later assignment `x.f = …` through a receiver the walk
  can type as `T` (`self` is the enclosing locus, a field is its declared
  type, a local is its `let`'s annotation or the literal it is bound to, a
  parameter its declared type); `T`'s own defaults are `T`'s, never the
  literal's. The walk is the reachability walk's: it starts at the
  group's functions and its loci, follows every call row (direct and
  interface dispatch), and follows a literal of a program locus into the
  locus's `params` defaults — the locus's own rows, less the default of
  every param the literal supplies, which never runs — and the hooks
  building it runs (`birth`, `run`, `drain`, `dissolve`), transitively: a
  locus a default it evaluates builds is built too, and a function an
  evaluated default calls is walked (a call no function's call rows state,
  so the model records it as a `Call` row of the default's owner). The
  group's own loci are read whole and followed the same way. An argument
  default runs at a call that leaves the argument out, by the caller, and
  is the caller's site; one a call supplies never runs. Which function a
  call resolved to and which arguments it leaves are the checker's
  (`omitted_args`), however the receiver is written. A const an evaluated
  expression reads is evaluated there: its initializer's literals and
  calls are the reader's; whether a name reads a const is the checker's
  too (an `or` handler's `err` is the error), and a const past the depth
  the walk follows is an unknown row at the read. Each default is read on
  the evaluation path the checker typed it on, so a call in a record
  field's default resolves as the checker resolved it there. A field assignment
  builds nothing (it is a set, not a construction); a literal of a
  program record type evaluates the defaults of the fields it leaves out,
  so a literal a default holds is the builder's site. **Fail-closed**: a
  call the walk cannot follow (through a function value, on an untyped
  receiver), an assignment through a receiver it cannot type, a literal
  whose type it cannot resolve, and — when `T` is the standard library's —
  a standard-library locus literal setting a named field (an interior
  whose defaults and hooks the walk does not enter, which may hand the
  field on to a `T` it builds: `SseReader`'s `bearer` becomes its
  `BodyReader`'s) each leave the law `uncertified`, never held, naming the
  site and why ("`Fetcher::get` builds `std::http::SseReader` setting
  `bearer`, a standard-library locus whose defaults and hooks the walk
  does not enter"). A row of `T` setting a named field is `violated`, the
  witness naming the builder, the type, the field and the path the walk
  took (`` `Http::make` builds `Reader` setting `bearer` (reached from
  `hosted_fetch`: Fetcher::get → Http::make) ``), with the site as a
  related location; a known violation outranks an unknown. A standard-
  library body appended to the program constructs values of its own, but
  as an interior of the program's sites, not a declaration, and is never a
  row. The type resolves as a literal's path does: a program type or locus
  by its name, an imported seed's through its alias (the mangler's rename
  table), a standard-library locus or type through its public path; a type
  never declared, or a field a locus has no param of (a locus with no
  params has none), is `invalid`. The
  model records every site as a `builds` row (owner, type as resolved —
  `Known` with its `opaque` interior mark, or `Unknown` with what was
  written — the fields set, how, and for a site in a locus param's default
  that param) — complete by construction, a type
  the checker cannot resolve a row and never a hole — the topology
  artifact's unhashed `builds` section (schema 1.24) states them for a
  program that has a `forbid builds` law, and the
  generated Lean package re-checks the law over the stated rows with a
  closure certificate (§ Claims as theorems, `forbidBuilds`).
- **`forbid flows(Source, args(G))`** (F.69, GH #2226) — explicit
  information flow of the mediation kind. The **source** is a type's
  field, `Request.prompt`, or a whole type, `Credential`; the **sinks**
  are the members of a group — its functions, and the calls into a
  standard-library module it holds (`args(std::log::*)` names the module
  inline, the implicit group of that one member). Read: along every path
  the call walk follows, no value **data-dependent** on the source is
  passed as an argument, or as a method's receiver, to a member of `G`.
  The facts are the model's data-dependence graphs (spec/model.md,
  `flow_nodes`, `flow_calls`, `flow_edges`): within a body, a value depends
  on what it is computed from — an assignment or a binding (a local is
  every value written to it, flow-insensitively), a field read of a
  dependent receiver (and of whatever selected it: `self.cs[k].n` is a
  value of `k`), an
  operator's operands (string building, a formatted string), a literal's
  fields and the record defaults it leaves, a loop's element and a
  `match` arm's bindings (the scrutinee), an `or` handler's `err`, and a
  standard-library or builtin call's arguments and receiver (`trim`,
  `split`, `to_string`); across a call of the program, an argument is the
  callee's parameter (a receiver its `self`), and the call's value
  depends on the arguments whose parameters the callee's return depends
  on — the callee's **summary**, the least fixpoint over the program, so a
  helper that hands back what it is given makes `id(req.prompt)` a value
  of the prompt and `id("x")` beside it not, while a helper that reads the
  prompt itself hands it to every caller. The **sources** are, for a field,
  every read of it on a receiver of the type, and every argument holding a
  value of the type handed to a sink (a whole request passed to the sink
  passes its prompt) or to a call outside the program (which may read the
  field out of it: formatting the request); for a whole type, every value
  whose type holds the type — its own, a generic's arguments, a record's
  or an enum's field types, transitively; a locus is a handle on its
  state and holds itself alone (its params are read out of it, each read
  typed as it is), so a locus holding a credential beside its logger does
  not make the logger read a value of the credential. A source reaching a
  sink's argument is `violated`, the witness naming the caller, the sink,
  the argument and the path through the functions it took (`` `Api::submit`
  passes a value of `Request.prompt` to `stream_publish` as argument 1
  (from a read of `.prompt` in `header_of`: header_of → Api::submit) ``),
  the argument and the source as related locations. **Fail-closed**, as
  every judgment is: a source reaching a place the walk does not follow — a
  field of the locus (`self.f = v`, read back by another method), a write
  through a parameter or a locus handle (the caller sees it), a
  standard-library method that may keep its arguments in a receiver that
  is no local value, a bus hop's payload (`T <- v`), a form's cell, an `or
  raise`'s or a violation's payload, a param of a locus literal — or a call
  it cannot follow (through a function value, on an untyped receiver),
  and a value the checker left untyped (it may hold the source) reaching a
  sink, a store or such a call, each leave the law `uncertified`, never
  held, naming the site and why. A known violation outranks an unknown.
  **Explicit flows only**: control dependence (a branch on the prompt
  deciding which constant is published) and timing are out of scope, and
  a standard-library call is assumed to keep nothing of its arguments but
  in its receiver. There is no declassification: a value any call computes
  from the source — a credential's `fingerprint()` included — is a value of
  it. The source type resolves as `forbid builds`' does; a
  type never declared, a field the type does not declare (a record type's
  field, a locus's param), or a sink group never declared is `invalid`. A
  law an imported main owns is judged in its own world (GH #2255): sources
  in a function outside it (or a root of a locus whose functions are) are
  not read, no call into one is followed, and the summaries are the
  world's own — a host's implementation of an imported interface never
  makes an imported function return what it is handed. The topology artifact's unhashed `flows` section (schema 1.25)
  states the graphs for a program that has a `forbid flows` law, and the
  generated Lean package re-checks the law over them with a summary
  certificate (§ Claims as theorems, `forbidFlows`).
- **`require always(P)`, `require before(e₁, e₂)`, `forbid
  concurrent(e₁, e₂)`** (F.69, LN4; RFC #2332 Tier 2) — temporal claims
  over the program's transition system (§ The transition system), each
  with an optional `invariant Q`. `P` and `Q` are predicates over
  **counts** — atoms `L ⋈ R` (`<=`, `<`, `>=`, `>`, `==`) of linear
  expressions with integer coefficients, joined by `and`:
  `published(topic T)`, `pending(topic T [at G])`, `delivered(topic T [at
  G])`, `sending(topic T [at G])` (sends begun and not yet made: a
  handler's replies in flight), `born(G)`, `ran(G)`, `ended(G)`. An
  **event** is a count of occurrences: `birth(G)`, `publish(topic T)`,
  `deliver(topic T [at G])`, `run(G)`, `teardown(G)`. Read: `always(P)` —
  `P` holds at every state the system reaches; `before(e₁, e₂)` — wherever
  `e₂` has happened, `e₁` has; `concurrent(e₁, e₂)` — some state has a
  step of each enabled, which `forbid` rules out. Each is proved through
  an **inductive invariant**: `Q` when written, else `P` itself (always),
  `e₂ <= e₁` (before), or nothing (concurrent) — and, when no step of the
  program tears down or recovers, the structural fact that nothing ever is
  (`torn` stays zero, so every send's copies are exact). The invariant must hold
  at the start, where every count is zero; every step must keep each of
  its atoms — from the invariant and the step's guard, the atom moved by
  the least the step can move it follows, by a linear certificate (§ The
  transition system); and it must imply the claim: `P`'s atoms; with `e₁
  <= 0`, `e₂ <= 0`; with a step of each event's guards, a contradiction.
  A failure is `uncertified`, refused at the claim's line saying what
  failed — the invariant atom the start breaks, **the step that leaves
  it** (a related location at the step: a send at its send site, any
  other at its declaration and where it sends), the claim atom the
  invariant does not imply — and, when a short run of the system reaches
  a state the claim rules out, the run, step by step. The system
  over-approximates the program, so such a run is a lead, not a witness:
  only a claim the start itself breaks is `violated`. A step whose
  outputs are unknown (an `on_failure` body) moves its counters without
  bound, and the refusal says so. A topic or group never declared is
  `invalid`. A message count over a topic a subscription takes through a
  pattern that takes other subjects too (`subscribe "rr.**"`) cannot be
  stated — that subscription's counters mix the subjects — and the claim
  is `uncertified` saying which subscription (under `at G`, only `G`'s
  subscriptions are read). A constant or coefficient larger than 2³¹ in
  size is past the checker's range and the claim is `uncertified` saying
  so: the checker never wraps an intermediate value (the constants of one
  side are summed exactly, and a sum past 64 bits is past the range). The topology artifact's unhashed `sys` section (schema 1.26)
  states the system for a program with such a law, and the generated Lean
  package re-checks each claim's invariant and certificates
  (§ Claims as theorems, `always`, `before`, `apart`).
- **`require eventually(P) under fair(G) decreases V`, `require
  conserves(C) across G`** (F.69, LN4; RFC #2332 Tier 2) — progress and
  conservation over the transition system, each with an optional
  `invariant Q`. `tokens(topic T [at G])` counts the messages of `T` in
  flight: pending in a subscription, or begun and not yet sent
  (`pending` plus `sending`). Read: **`eventually(P)`** — from every
  reachable state at which the static tower is born and nothing is torn
  down, every run that is weakly fair to `G`'s steps (the steps of `G`'s
  loci, their sends included, but a teardown and its sends: a step that
  can fire at every state from some point on is taken) and takes no
  teardown reaches a state where `P` holds — a run that stops, at a
  state where no step but a teardown can fire, included: it stays where
  it stopped, so a goal still owed there is not reached; **`conserves(C)`** —
  every step of `G` leaves `C` where it was. Progress is proved through
  the **ranking** `V`, a linear expression over counts: the invariant
  (`Q`, and the structural facts) keeps `V` at or above zero; no step a
  run takes raises `V` (or the invariant, the start facts and its guard
  contradict); and wherever an atom of `P` fails, a **helpful** step of
  `G` — one that lowers `V` by at least one — is enabled, and no other
  step can disable it before it is taken. A run where `P` never holds
  would then lower a natural number infinitely often and never raise it.
  A wrong ranking is refused at the claim's line naming **the step that
  raises it**, and a missing one asks for it; a fair group none of whose
  steps lowers it, or whose helpful step is not shown enabled where an
  atom fails or can be disabled by another step, is refused saying which.
  Conservation is proved step by step: each step of `G` moves `C` by
  exactly zero, or the invariant and its guard contradict; a step that
  moves it is named with what it moves it by. The generated Lean package
  re-checks both (§ Claims as theorems, `eventually`, `conserves`).
- **`require separate_domains(all A, all B)`** (GH #1327 § 5) —
  every arranged instance of a locus selected by `A` is assigned an
  execution domain distinct from every arranged instance selected by
  `B`. The claim reads the model's `realizes` and `placed_in` rows:
  declaration groups select all their instances, including replicas,
  without implicitly selecting descendants. Domain identity is the
  scheduler domain: the main domain, a named pool, or a pinned instance
  and the children inheriting its domain. Distinct pinned instances or
  pools are separate even when their CPU affinity overlaps; this makes
  no CPU-isolation or timing guarantee. This checks the declared
  execution arrangement; backend placement approximations and the
  scheduling of lifecycle callbacks retain their existing contracts.

  Both groups must select loci, and every selected locus must have a
  represented instance or a recorded unknown population. An empty
  selection (even `may_be_empty`), a function-only selection, or a
  selected declaration with an exact zero population is `invalid`.
  A known pair sharing a domain is `violated`, including one instance
  selected on both sides; the evidence names both instance paths and
  their shared domain with source provenance. Relevant placement or
  population holes, or a missing placement row, make the result
  `uncertified` when no such pair is known. Unknowns outside the
  selected declarations do not withdraw this proof. Invalid selectors
  take precedence over evaluation; otherwise a concrete collision
  takes precedence over uncertainty.
- **`require no_silent_loss(topic T | all G)`** (GH #1327 § 2) — no
  modeled boundary on a named route is configured to discard
  silently. A route is a wire subject; `all G` takes every route a
  member publishes or subscribes (a group touching none is an error);
  a wildcard endpoint contributes every modeled address its pattern
  matches (`wildcard_match`, the address read as literal send text —
  a topic, send or binding address spelled with `**` included) plus
  the pattern itself for the unmodeled remainder, and on a pattern route endpoints and holes
  are matched by subject-set overlap. Read from the model at every boundary on the route: the topic's
  `on_unmatched: swallow`, a subscription's `drop_old` / `drop_new`
  shed policy, a send's `or discard`, a binding whose loss behavior
  is `drop`. A refusal the caller observes (`on_unmatched: fail` or
  `on_full: fail` with `or raise` / `or wait`) is not a silent
  discard. `violated` lists every silent setting; `uncertified` (never
  `holds`) when a send routes its refusal into a custom handler, when a
  connect-side binding's link loss is supervision policy and not every
  send waits, when a hole hides the route's endpoints, or when an
  unresolved publisher may reach the route — a function-grain
  `ComputedSubject` hole whose locus's declared publish patterns
  overlap it (no declared pattern: every route), any other
  function-grain hole hiding PUBLISHES, or stdlib absorption residue
  that can address it. A silent
  setting outranks an unproven one. Policy only: accepted-message
  accounting and durability across process failure are out of scope.
- **`cover topic in seed(a): subscribed_by(some G)`** — bounded
  universal: every topic the seed imported as `a` declares has a
  subscriber in G. Every uncovered topic is named. A seed with no
  topics is an error at the claim (an empty coverage domain holds
  vacuously).
- **`count publishers|subscribers(topic T) ==|<=|>= N`** — the
  cardinality family over distinct loci; `== 1` is the invariant
  behind every single-writer pattern, and a violation names the
  competing writers.
- **`cover keys(topic T [in LO..=HI]): delivered_to(exactly_one G)`**
  (GH #1327 §1) — routing coverage and exclusivity. For every
  permitted key `k` of the `keyed_by` topic `T`, the registrations of
  group `G` that receive `k` number exactly one: `|R_G(k)| = 1`. A
  *registration* is one instance of a subscribing locus — three
  arranged replicas of one `subscribe` are three. Recipients outside
  `G` are not counted (an audit subscriber does not break a worker
  group's uniqueness), but they take part in routing: a
  `where key == _` fallback hears only the keys no filter, in any
  group, matched. The *permitted keys* are the stated integer interval
  `in LO..=HI` (inclusive; written `-3..=3` with a sign), or, without
  it, what the topic's publish sites can produce — the whole `Int`
  range, `{false, true}` for `Bool`, every value of any other key
  type. The recipient rule is the one the `@budget(fanout)` account
  uses (`key_routing`): one query, two callers. Keys are decided
  symbolically — the permitted domain is cut by the registrations that
  exist into the keys some filter names and the intervals (or "every
  other value") none does — so an `Int` key costs a handful of cases,
  not 2^64. A violation names every uncovered key or interval, or the
  registrations (handler, filter, instance path) that overlap on a
  key. **Fail closed:** where the graph has an unknown the claim is
  `uncertified` with the reason — a filter whose value is not
  statically known (`where key == self.id`) on a locus that has
  instances, a locus that can also be born outside the arrangement
  (an incomplete population), a hole hiding subscriptions, instance
  counts or key filters on the topic, a topic with no publish site
  and no stated interval, and — with no stated interval — a publisher
  the model could not resolve that may send on the topic's wire (a
  send to a computed subject whose locus declares a covering
  `publish` pattern, an unanalyzed body, a stdlib interior; the
  model records these at function grain, not on the topic, so they
  are asked for by wire through `model_query::unresolved_publishers`):
  such a publisher may send keys outside the domain its publish rows
  give, and the diagnostic names it. A stated interval is the domain
  whatever such a publisher sends. Where the statement is malformed
  it is `invalid`: an unkeyed topic, a key interval for a non-`Int`
  key (the `keyed_by` field's declared type decides, whether or not a
  publish site or literal filter exists), a group with no locus
  members. Never `holds`. **What it proves:** in
  the modeled arrangement, each permitted key selects exactly one
  registration of the group. **What it does not:** a different
  arrangement (a replacement, a restart or a runtime birth changes the
  live registrations — preserving uniqueness across them needs a
  stronger invariant over live registrations and incarnations);
  exactly-once *processing* (that needs request identity, retry,
  persistence and acknowledgement semantics); that a publisher
  produces only permitted keys (an out-of-interval key is outside the
  claim; the topic's `on_unmatched` policy governs it); or delivery of
  a cell the queue sheds or a binding drops (loss policy is a separate
  claim family).
- **`during P`** on `forbid` — restricts sources to the named
  phase of each source locus (`during birth` is the quiet-boot
  claim), evaluated against the model's **phase relation** (#392):
  lifecycle hooks (`birth`, `accept`, `release`, `run`, `drain`,
  `dissolve`) are hook-phases the runtime drives; an ordinary method is its own
  source-slice phase. The relation is exported in the topology
  artifact, which is what makes a `during` row independently
  re-derivable. A phase naming nothing in the group is an error,
  not a vacuously-holding claim.
- **`avoiding G`** on `forbid` — masks G's vertices out of the
  walk, which makes it the interposition form: "every path from A
  to B passes through the gate" is `forbid reaches(A, B) avoiding
  gate`.

**Indexed effect families** (#382 phase 3): `domain wing = { delta,
gamma };` declares a closed index domain; `effect knowledge(wing);`
declares a family. Every instantiation `knowledge(delta)` interns
as an ordinary declared class and `knowledge(*)` as an
auto-populated composed class over all of them — the whole feature
is a reduction onto shipped machinery (masks, `only:` complements,
cross-seed remap, did-you-mean), so a misspelt index is an
undeclared-class error and a domain member added later lands
OUTSIDE every existing `only:` contract (#354's fail-closed,
inherited rather than re-derived). The domain must be declared
earlier in the same file as the family. Companion:
`@budget(<user class> = N)` bounds calls to declared carriers of a
class along any path, with the same loop, recursion and indirect
unboundedness rules as every per-call dimension: a loop or a
recursion is unbounded when it carries what is counted, and repeats
zero when it carries none.

The value all of this is derived FROM — the typed, provenance-bearing
`ApplicationModel`, its holes and capabilities, the laws it must
satisfy, and the discipline a new judgment family follows — is
specified in [`spec/model.md`](./model.md). This document specifies
what is CHECKED and what is SERIALISED; that one specifies the IR
sitting between them.

Beside the topology artifact, `hale check <t> --dump-requirements`
emits the **requirements artifact**, what the program needs from its
environment (§ "The requirements artifact" below).

**The topology artifact** (#382 phase 2; schema 1.17):
`hale check <t> --dump-topology` emits a PROJECTION of the model
(lossy by construction; see [`spec/model.md`](./model.md)) —
sorts (loci, fns, topics), relations (calls with **weights**: loop
nesting, unbounded-loop membership, interface-dispatch tags;
publishes; subscribes), the through-stdlib **contracted** edges
(`calls_via_stdlib`: user→user paths whose interior is stdlib
bodies, collapsed to their endpoints with a conservative loop
flag, so reachability over the artifact matches reachability as
evaluated — the flag is the MODEL's, true whenever any contracted
path is loop-nested; schema 1.13 adopted that reading over the
pre-model walk's, which never revisited a stdlib body a looped
path reached second, and a program where the two differ takes a
new `shape_hash` and one re-record), the declared **groups**, the effect **labels**
(declared carriers), the **phase relation**, the **seed sort**,
the compiler-**derived** per-fn effect sets, the **supervision**
relation (schema 1.10, downstream handoff — one row per
`on_failure` handler: supervising locus, supervised child + error
types, the recovery ops the body invokes, and a literal retry
bound when one is written; a policy change moves `shape_hash`,
and `provenance.supervision` carries the spans, so the observer's
live RESTART/SUPERV_TRANS stream finally has declared policy to
anchor to), and the **unknowns**
(fns with indirect calls, untyped-receiver calls, dead
uninhabited-interface dispatch, or computed publish subjects), all
in author spelling — plus every named claim's normalized form and
result, under a schema version and a `shape_hash` (FNV-1a/64 over
the canonical model half; claim RESULTS are excluded, so one
topology under different law keeps one shape). Schema 1.11+
(GH #476 Change 6) adds three unhashed, digest-covered typed
sections: **`law`** — every lowered `ClaimIr` row with its
ordinal, origin (`main` / `constitution:<name>` / `library` /
`annotation`), judgment **family** (`reachability` / `boundary` /
`endpoint` / `bound` / `causes` / `depends` / `budget` /
`certificate` / `unmigrated` / `fleet`; `unmigrated` is now
unreachable and kept only so an older artifact decodes),
machine **verdict**, a TYPED **`law` payload** (one tagged object
per `ClaimIr` variant carrying the law's operands — each reference
as `{"name": <raw canonical identity>, "display": <author
spelling>, "resolved": bool}`; the raw half is the machine join
key, the same deliberate raw/display duality the `topics` section
carries), per-certificate **`certs`** evidence keyed by
certificate ordinal for the certificate family, and source
provenance, plus `law_digest` (the law table's semantic digest)
and `inputs_digest` (the analysis-inputs digest) — the ties a
consumer checks before trusting external evidence against this
artifact; **`capabilities`** — the model's positive completeness
account, typed (`exact_cardinality` is derived: endpoint counts
come from a closed-world enumeration and are exact unless a hole
says otherwise; `exact_costs`, added by Change 5h, vouches the
per-call COST account — allocation sites, frame estimates and
blocking points, carried site-grained in `relations.costs`
because a per-call budget is a statement about one invocation and
the loop flag is what turns a finite count into an unbounded one.
The three call-hole kinds REQUIRE the COSTS bit: a call whose
target the caller chooses is exactly where a quantitative law must
not certify through); and **`adequacy`** — per migrated judgment
family, `exact` when capabilities vouch every relation family that
judgment consumes, else `degraded` (the certificate family
consumes PUBLISHES — a publish-set contract cannot prove a
computed subject in-set). As of schema 1.17 every family is
judged over the model: `causes:` (Change 5f), `depends:` (5g) and
`@budget` (5h, through the evidence sidecar) import no outside
verdict. No non-passing law row can coexist with a `clean`
document verdict. The emitted model half — and
`shape_hash` — come from the `ApplicationModel` projection
(`project_model_half`), and so do the unhashed `sources`,
`provenance`, and `topics` sections (`project_unhashed_tail`);
the legacy gathering is gone: Change 10 deleted the evaluator, and
the corpus differentials it was the comparison arm of are now
committed snapshots of its final answers. Bus selectors in the `law` payload
serialize their resolved CANDIDATE sets (the topic identities and
wire patterns the selector matched) plus the selector's own
source location; `capabilities` carries `exact_publishes` and
`exact_subscribes` as INDEPENDENT flags, and per-family
`adequacy` reads the positive account — a family is `exact` only
when capabilities vouch every relation family its projection
consumes (holes are the validation cross-check, never a source of
positive knowledge). A payload contract carries a structural
`opaque` discriminant — `opaque` is not a reserved word, so a
struct field literally named `opaque` keeps its structural shape.
The `law` section also carries the CANONICAL catalogs:
**`fn_universe`**, **`loci`**, **`groups`**, and **`topics`** as
`{name: <raw canonical identity>, display}` pairs (topics add
their wire `subject`; from schema 1.22 groups add `fns`, the
function-grain membership the reachability judgment reads — a locus
member's summarized functions, the function members and the functions
of a stdlib module loaded on demand that a `std::…::*` member names,
less a set difference's excluded functions — each a `fn_universe`
display, required in a 1.22 row and refused in an older one), **`subjects`** (the wire-subject pattern
universe), and **`effect_classes`** (each class with its
`declared` / `cyclic` status). `fn_universe` covers every
function the model knows — wider than the legacy `sorts.fns`, which
holds the summarized ones (a failure handler is not). A resolved reference
must match one exact `(name, display)` pair — the raw half is
the machine join key and is anchored, not merely
cross-row-consistent — and the catalogs are cross-tied to the
`topics`/`groups`/`sorts` sections other consumers join on. A
`groups` row is the group's AUTHORED selector list (the model's
`GroupSelector`, spec/model.md): a named locus or fn, `program`,
`alias::*`, `std::m::*`, `role R`, and for a set difference its base
(`program` or another group of the artifact) followed by one
`except X` per exclusion; `hale topology graph` admits each form, and
its claim view highlights a group's `law.groups` `fns`, exactly the
functions the law was judged over. Bus
selectors keep their candidate sets, and admission RECOMPUTES
each set from the catalogs with the compiler's own matching rule
(`bus_ref_matches`) — a candidate swap under an unchanged
selector name is refused. Legacy `claims` rows carry the law `ordinal`
they project from. **One shared admission**
(`validate_law_account`) runs for Track A rendering AND fleet
composition: it decodes every payload against the closed
per-kind shape (unknown fields refused), resolves every
`resolved: true` reference against the artifact's own catalogs
(loci, groups, topics, phases, seeds, effect classes,
`fn_universe`), refuses a `holds` verdict over any unresolved
operand, re-renders each certificate's expected form from the
typed operands and requires the row's `certs` to match it (an
operand swap cannot keep the old certificates), requires the
`lowered` section to project ONE-TO-ONE from the typed account —
every lowered row carries its law `ordinal` (and certificate
`cert` ordinal where applicable) and must match the form, result,
and subject re-rendered from the typed operands, and every
generated expectation must be met, so deleting law rows orphans
their evidence even in an annotation-only artifact — recomputes
per-row and document verdicts from the evidence, checks the
one-to-one claims-to-law projection in both directions, requires
the `law.legacy` report — the old engines' verdicts for rows that
are still `unmigrated`, keyed by ordinal and by a form FINGERPRINT
re-rendered from the typed operands, so an operand mutation
orphans the entry. As of schema 1.17 NO family is unmigrated, so
that report is empty for every program; the section survives only
so an artifact written by an older toolchain still decodes. Every
row that renders a compatibility form must STATE it, and admission
re-renders it from the typed payload — that is the operand binding
for a judged row, which imports no outside verdict at all. A
`causes:` row naming an undeclared or cyclic class still cannot
hold — refuses fleet-family
rows outright (an application artifact does not own a fleet
account — that is Change 7's), and recomputes `adequacy` from
`capabilities`. Static invalidity DOMINATES (round 7): an
unresolved operand or an undeclared/cyclic effect class makes
`invalid` the ONLY admissible verdict — a replayed engine result
is never an alternative — and otherwise a certificate row's
verdict is EXACTLY its recomputed evidence severity. A subject
outside the legacy analyzable universe carries no certificates
and judges `uncertified` with its residue on the row (round 8):
`sorts.fns` for fn subjects, the `analyzable` flag on `law.loci`
rows for phase contracts — an unanalyzed body is residue, not
invalidity. An implicit lifecycle phase with no hook body gets a
SYNTHETIC `Holds` certificate from the evidence layer (no hook
performs no effects), so `@phase_effects(birth: {})` on a
hook-less locus is `holds`, not a missing report. Beyond the
statically decodable invalidities, the claims evaluator's other
legitimate `Invalid` outcomes (an operand outside a verb's
domain, projection vacuity, an empty `during` slice, `avoiding`
overlap, …) admit by RETAINING the judgment's explanation — an
`invalid` row must carry either a decodable invalidity or its
judgment's evidence, and an unanalyzed `uncertified` its
residue. Machine-`invalid` rows may still
PRESERVE an old engine's report (`law.legacy`, keyed budget
`lowered` rows) — bound by fingerprint as optional evidence,
never demanded and never overriding the machine verdict, so an
older artifact's cyclic-class rows still admit. Nothing the
current compiler emits populates `law.legacy` any more. The catalogs are
CLOSED: unique in both halves and in exact bijection with the
`topics` / `groups` / `sorts.loci` sections (`fn_universe` covers
`sorts.fns`), so selector recomputation cannot be widened
underneath a certificate. The artifact carries a typed
**`endpoints`** section (round 8) — every bus endpoint at
wire-subject grain with its verb and `via: site | declaration`,
including a DECLARED publisher with no send site, which the V1
site-grained relations never show — and `law.subjects` must equal
exactly the subjects the endpoint and topic sections carry, in
both directions. The endpoint section is NOT a second authority
(round 9), and endpoint identity is TYPED (round 10): every row
carries its wire subject and, when a declared topic covers the
end, the topic identity (`declared_topic` is the model's
syntactic fact — a literal address whose text collides with a
topic display stays a literal, never inferred from strings; a
topic-typed row's subject must equal the topic's wire subject).
Site rows are LOSSLESS (rounds 11–12): each carries its
owning fn/handler, authored site ordinal, and AUTHORED SPAN, with
exactly one occupant per (verb, owner, site). They project onto
the V1 relations at (owner, name) grain under their OWN declared
identity — a topic-covered end by the topic display, a literal
end by its text — and their per-owner SPAN MULTISETS must equal
the span-grained provenance section one-to-one (the V1 rows
dedup; the provenance spans do not, so a typed site row cannot
disappear behind a collision). Declaration rows come from the
typed **`declares_publish`** relation section and keep the OWNING
LOCUS in the compared identity — a declaration cannot move
between loci while a `require publishes` verdict rides on the
original owner. The relation's canonical identity is
`(locus, subject, declared_topic)` (round 13): a literal
declaration whose text equals a topic's wire subject and the
typed topic declaration are distinct endpoint facts, and BOTH
survive regardless of declaration order — the model schema
represents them separately, exactly as `BusSubject::canonical`
and the endpoint judgment distinguish them. Closures never
participate in locus analyzability: they are invisible to the
certificate machinery at every scope (a top-level closure-only
locus already certifies synthetically), so the builder and
admission share one membership rule — only members that produce
function entities the engines could walk count. The residual is CLOSED as of schema 1.12 (Change 7's
versioned shape transition): the canonical endpoint identity —
verb, owner, source-order site ordinal, byte-exact wire subject,
and declared topic — is part of the HASHED model half
(`endpoint_identity`), and the unhashed endpoint sections must
agree with it exactly. Substituting a colliding literal's content
now contradicts the hashed half; rewriting the hashed half
changes the program's shape identity, which is what replay
admission and recorded baselines compare. Shape hashes changed
for every bus-carrying program at this transition — re-record
baselines and `.halerec` recordings once.
Analysis coverage is FUNCTION-grained with THREE typed
states (rounds 10–11): `analyzed` (the body was walked),
`summarized` (a behavior-summary row exists — this set IS the
legacy `sorts.fns`, the hashed anchor), and whether a certificate
engine emitted a report (the evidence account). Failure handlers
carry the typed `FunctionKind::FailureHandler` — no consumer
infers handler-ness from a display prefix. The coverage laws — `analyzed ⇔ summarized` (both
directions: a summarized body was walked and a walked body is
summarized, anchoring `analyzed` to the hashed `sorts.fns`);
failure handlers never analyzed; the legacy fn sort equals the
summarized set; an unanalyzed body RETAINS its `UnanalyzedBody`
residue and an analyzed body carries none; and (rounds 14–15)
`LocusDecl::analyzable` DERIVES from the CLOSED ownership
account: every function carries its canonical `owner`
(`Some` for methods, hooks and failure handlers; `None`
for free functions), `member_of` must be a total, exclusive
partition agreeing with it exactly (a free fn appears in no row;
every other kind in exactly one, at its owner), and a locus is
analyzable iff every relevant owned member (all kinds except
failure handlers) is analyzed, an empty set vacuously so — so a
membership row can be neither deleted nor moved to launder
coverage or group projection — and ownership is anchored to the
ENTITY IDENTITY itself (round 16): `owner = Some(l)` requires the
function's raw name and display to encode `l` as their prefix
(`Hidden::poke` cannot canonically be owned by `App`), with the
owner id range-checked directly, so even a fully coordinated
repoint (owner + row + both analyzability flags) is refused.
Ownership is coverage-bearing and folded into the evidence
coverage digest. The artifact's `law.fn_universe` rows carry the
typed owner (present iff the kind is non-free, display-anchored,
resolving to a cataloged locus), and admission's locus coverage
recomputes from IT — never from display-prefix recovery. All of these laws live
in ONE shared validator (`ApplicationModel::validate_coverage`),
called by `ApplicationModel::validate` and by
`EvidenceTable::validate` alike: the same coverage state is
lawful (or refused) at the model, the sidecar, and the artifact.
Coverage is BINDING in the sidecar API too:
`EvidenceTable::validate` categorically refuses a certificate
payload for a subject or phase whose typed coverage says no
report exists — fn eligibility requires BOTH `analyzed` and the
hashed `summarized` anchor, and locus eligibility recomputes the
member coverage from the typed `member_of` relation rather than
trusting the flag (round 14) — a matching digest proves the
sidecar repeated the model's bits; this proves its evidence obeys
them. `law.fn_universe` rows carry
all three facts, and the SUMMARIZED subset must equal `sorts.fns`
exactly. `law.loci`'s
`analyzable` flag recomputes from the member coverage: a locus
with executable members is analyzable iff all its non-`on_failure`
members are analyzed, and a MEMBERLESS locus is vacuously
analyzable (no body to walk — every phase contract holds by
absence), so the flag is recomputable in both directions. An
implicit lifecycle phase's certificate must be exactly the
synthetic `holds` with no diagnostics. Coverage also participates
in EVIDENCE IDENTITY: the sidecar carries a coverage digest
(`TopologyShapeV1` deliberately excludes coverage for recording
compatibility), and a judgment refuses a sidecar derived beside
different coverage as stale.
The **`law.issues`** account (round 9) serializes every
table-level law-selection failure — lowering issues (unknown or
cyclic constitutions, illegal adoption, collisions) and the
judgment pre-pass (duplicate claim names) — with source
locations; it participates in `law_digest` (the canonical
fingerprint covers `{issues, rows}`) and in the document verdict
(a non-empty account is `law_failed`), admission validates each
entry like any diagnostic, and the duplicate-name case is
recomputed from the rows themselves — no claim error disappears
between checking and artifact projection. A row judged `invalid`
because law selection refused one of its groups (a member that did
not resolve, a duplicate or vacuous group, a set difference over a
refused base or exclusion) retains the refusal as its row evidence —
the group, its selection status and the operand's location — so
admission never meets a bare `invalid`. The evidence engine's
`ANALYSIS_SEMANTICS_VERSION` is 10. It moves whenever the
producer's RESULTS move, because `validate` compares digests and
never the implementation: v3 was round 8's synthetic
implicit-phase certificates and report-less subjects judging
`uncertified`; v4–v6 are GH #476 Change 5h, where `@budget`
joined the evidence pipeline and its quantitative results changed
(fan-out became a per-scenario execution count, cross-seed calls
resolve, an unknown subscriber population stopped reading as an
absent one); v7 is GH #533, where a call through an interface-typed
field stopped resolving against the field's default literal and
fans to every conformer, so a constructor override can no longer
hide a carrier; v8 is GH #540, where that fan-out narrows to the impls the
program stores into the slot (see *Interface dispatch fans out* in
the claims chapter) and stays at every conformer when a write is
one the pre-pass cannot name. Version 9 adds instance-domain separation
(GH #1327). Version 10 matches bus deliveries by wire, checks grants by
declared topic and separates literal routes from named endpoints
(GH #2555). Evidence produced under an earlier version cannot
share an `inputs_digest` with this one. Both digests are RECOMPUTED at
admission: `law_digest` is the canonical-JSON fingerprint over
the law rows (serde-canonical rendering, fnv1a64 — a row edit
under a stale digest refuses), and `inputs_digest` must equal the
consuming binary's analysis-inputs digest (evidence produced
under a different stdlib/analysis snapshot is refused — re-dump).
Evidence is VALIDATED, not presence-checked: every diagnostic
carries a non-empty message and paired provenance resolving to a
known source, a migrated `violated` / `uncertified` row must
retain its judgment's evidence (the countermodel / the residue),
and a violated certificate must retain its diagnostics.
Evidence locations are source-space-honest: a diagnostic whose
span lives in a FOREIGN offset space (stdlib parse space, another
seed) is never re-resolved against bundle sources — the
projection carries a per-diagnostic discriminator, so numeric
overlap with a bundle file cannot misfile stdlib evidence as
application code. No row bridges to an old engine: every
family is judged over the model, and a subject the judgment
cannot start from — a body outside the analyzable universe — is
`uncertified` WITH its reason rather
than silently absent. The legacy `claims` / `lowered` string rows
remain, now PROJECTED from the canonical model path; `semantics`
bumps to 2 because the machine verdicts are stricter in two
documented places (a certificate naming a cyclically-defined or
undeclared effect class is `invalid`, never a vacuous `holds`;
`require attributed` over an unanalyzable body is `uncertified`,
never a fail-open `holds`), and the document `verdict` follows
the machine.

**One authority (GH #476 Change 9).** Those verdicts are also what
`hale check` reports. Until Change 9 the checker ran a second
evaluator that re-derived reachability, boundary, endpoint and
bound from source while the artifact read the judgment engines over
the canonical model; a corpus differential could hold the two
equal, but only one of them could be right about a program the
differential did not contain. The checker now judges over the
model, so a document and the compiler that produced it cannot
disagree about a law. Two consequences are user-visible:

  * the stricter rules above now apply at check time too — a
    `require attributed` claim over a body with an indirect or
    opaque call is `uncertified`, and a build that passed on the
    old fail-open now fails;
  * an `only edges` grant naming an undeclared topic is refused as
    an invalid law (with a did-you-mean hint) instead of being
    silently dropped, which had the effect of evaluating a weaker
    claim than the one written.

Changes 5f–5h then migrated the last three families — `causes:`,
`depends:` and `@budget` — and Change 10 DELETED the second
evaluator (about 1900 lines). Its corpus differentials, which
could only ever hold two implementations equal, are now committed
snapshots of its final answers: a diff in
`claim_diags_snapshot.txt` or `law_rows_snapshot.txt` is a
user-visible change to what `hale check` says or what the artifact
records. The lowered-certificate comparison stays a live
differential, because the certificate ENGINES were never what was
being migrated.

A law that cannot be certified is now LOUD in every family. The
checker appends diagnostics, not verdicts, so an `uncertified` row
with no diagnostic used to compile clean while the artifact marked
the document `law_failed` — the same disagreement this change
exists to remove — and left the row with no evidence for admission
to find. Every non-holds row states its reason.

What the claim surface still owns is law SELECTION — which laws
exist at all: clause enumeration, constitution adoption and
identity, group resolution, the library/world tier rule. Selection
is not judgment, and it has exactly one implementation, consumed by
BOTH the checker and the artifact lowering: a selection refusal
appears in the document's law-issue account, so the two cannot
report opposite answers about one program. It does not consult the
bus graph: deciding which laws exist is a question about clause
text, adoption and membership.

Selection's verdict on each group declaration is CARRIED with the
lowered laws, in four states — resolved; intentionally empty
(`may_be_empty` on a group whose every selector resolved); selector
failed; declaration refused (declared twice, or empty without
saying so). Every GROUP OPERAND is a domain — the source and destination sets,
`only edges`' two ends, `bound`'s `from`, an endpoint family's
group, and `forbid reaches`' `avoiding` gate, whose members become
the mask that removes paths from the walk. A law quantifying over a
group in either invalid state, in ANY of those positions, is
**invalid**, never a vacuous `holds`: a verdict over a domain the
compiler rejected has no witness and describes no program. Only the
intentionally-empty state holds vacuously — that is what declaring
`may_be_empty` is for, and it authorizes an empty group, not a
misspelled member.

The status is carried rather than re-derived because the two are not
the same question. An unresolved selector leaves nothing behind in
the model, so a member-count test reads `{ Missing } may_be_empty`
as intentional, `{ Worker, Missing }` as whole, and a name declared
twice as fine — while the model keeps the LAST declaration and
selection keeps the first. Each judges a law against a domain
selection refused.

Judgment runs only over a program that denotes a valid model. The
model is a description of a checked program, and some
parser-valid, checker-invalid programs derive deliberately unlawful
models (a key filter on an unkeyed topic mirrors the checker's own
refusal). The checker therefore judges claims only once the
resolver and the type checker agree; claim errors themselves do not
gate it, since a program whose only failures are broken laws still
has a valid model, and hiding the rest of its laws behind one
failure would be its own fail-open.

The artifact's own identity is pinned by a committed baseline of
`origin -> shape_hash` over the corpus rather than by a rival
serializer: a model change that would move an artifact hash — and
with it the replay admission of every existing recording of that
program — fails the baseline gate with a regenerate hint, so the
move is a decision in a diff. A **provenance**
section carries per-edge and per-decl source spans as
bundle-global byte offsets; it is excluded from the hash on
purpose — moving code must not change the shape identity.
A **`topics`** section (unhashed, #399) carries the per-topic
OBSERVATION identity: the wire subject, the canonical payload
shape, and `payload_hash` = FNV-1a/64 over
`wire_subject ++ ':' ++ shape` — byte-identical to the value the
native emitter registers in the runtime observation manifest
(`lotus_obs.c`; the shared implementation is
`hale_types::topic_identity`, which codegen also calls, so binary
and artifact cannot drift). This is the reconciliation ruling for
the compiler-side vs runtime-side identities: they stay separate
(payload field shape does not affect claim evaluation, so it is
not part of the model `shape_hash`), and the artifact is the JOIN
document — a recording/WAL segment carrying `(name, shape_hash)`
matches a row here and thereby names the exact checked topology
it ran under. The `subject` field stays raw (it is the join key);
a subject-less topic registers under its declared — possibly
mangled — local name, so shared topics should declare `subject:`
to fuse across binaries. The exact definition and test vectors
live in iris PROTOCOL.md §4.
`--check-topology-shape <path>` gates the model identity alone —
`shape_hash` — so claim renames and source motion pass while a
changed graph fails. `--check-topology <path>` diffs against a
committed baseline and
fails with a regenerate hint — the `.hale.effects` precedent: an
unreviewed topology or law change fails CI the way an API break
does. Both gates compare the artifact of the model the check judged
the laws over; a program that does not typecheck has no model, so
they refuse it as `--dump-topology` does, naming the error kind, and
exit 1. v2 scope: every claim verb replays independently over the
exported relations — `forbid`/`only edges` including
through-stdlib reachability, `require`/`count` cardinality,
`cover` via the seed sort, `during` via the phase relation,
`bound` over user classes via labels + weights (dispatch
alternatives group by (from, interface, method) and fold with
max). Remaining compiler-certified: `bound` over built-in classes
(site counting through the stdlib interior, deliberately not
serialized) and any counting walk past its step ceiling (the
reachability walk and the interior absorption have none: each visits
a vertex once, GH #2407). The derivation
(source → model) remains the trust root.

**§8 — one schema of record** (#392): every fn-grained certificate
— each `@effects` assert, each `@phase_effects` phase contract,
each `@budget` in both families — is REPORTED as the claim form it
is pointwise sugar for, with its verdict, in the artifact's
`lowered` array (`forbid reaches({F}, effects(money))`,
`bound alloc <= N on paths from {F}`,
`only effects {…} on {L} during birth`, …). Rows come from the
same evaluations that gate the build, so the report and the build
cannot disagree. The traversal substrate is already one engine
(the shared call-graph walker plus the shared summary and the
shared fail-closed predicate); the annotation voices keep their
diagnostics.

**Library-tier claims** (#392 thread 2): a TOP-LEVEL `claims { }`
block — legal outside any locus — is the LIBRARY tier: a seed
swears about **itself and its own boundary**, the block travels
with the import, and it re-evaluates in every closing build over
the merged world. Checked standalone, a library's claims evaluate
over its own world; at close, the same sentences quantify over
everything the merge added — a second subscriber the app wires
onto a library topic violates the library's own
`count subscribers(topic T) <= 1`, reported with seed attribution
(`pay::single_settle`, never a mangled symbol) and pointing at the
library's own claim line. World-quantification stays main's: a
seed that declares `main locus` states its law inside that locus,
and its writing the top-level form is a check error. That tier
split is the enforcement surface for "a dependency may not brick
downstream builds with world-claims" — a library can only NAME
what it can see (its own decls and its own imports), and its
traveling block is marked at the mangle stage, which only ever
touches imported seeds. Group and topic references inside a
traveling block canonicalize to mangled decls exactly as group
decls do (#334); claim names are never mangled.

**The world is every `main locus` the bundle declares.** World law
is read from a column of the entry row (`EntryRow::world`): the
entry's `claims { }` block and an imported
application's, each in declaration order. The column is wider than
the entry on purpose. Which declaration a seed runs is the entry's
question (`spec/semantics.md` § Bundle-wide rules: an imported `main
locus` is never the entry); whose law binds the world it closes is
this one, and an application's inline law keeps binding when another
seed imports it, whether or not the importer has a `main locus` of
its own. A bundle with any `main locus` closes a world, so a
top-level `claims { }` block of the closing seed's own is refused
there.

**An imported main's inline claims keep their own seed's groups**
(GH #733). A `main locus`'s `claims { }` block is world law, and an
application that another seed imports still carries that block
through the merge: an importing test seed, or a fleet composing the
application, closes a world in which the imported main is the only
main, so its clauses are the law evaluated there. The group names in
those clauses are resolved in the seed that WROTE them — the same
import-rename table a traveling library block and a `constitution`
resolve through — so a claim means one thing whether its seed is
checked directly or through an import, and an importer's group of the
same name is never substituted for the declaration the claim was
written against. Resolution never *widens*: a name no declaration
answers is still an unknown-group error, never an empty set — and
(GH #774) an undeclared group is an error in the seed that WROTE the
claim regardless of what an importer declares. A group reference
nothing in its own seed answers is bound to that seed at the merge,
so an importer's same-named group cannot answer it and the error
cannot disappear downstream; the diagnostic names the group the
author wrote. This holds for an inline main-locus claim, for a
library-tier block (both of which swear about their own seed's
boundary), and for a `constitution` declared by a seed that itself
declares `main locus` — such a constitution can be adopted by
nothing but that main. A POLICY seed's constitution is the one
exception, and by design: it closes no world, so its group
vocabulary is the adopting entrypoint's to declare (below, "Groups
are not implied").

**An imported main's law is judged in its own world** (GH #2217).
The adopting entrypoint of a constitution an imported main adopts is
that main, not the importer: the clauses it adopts, and its inline
ones, read the built-in `program` as the declarations of the seed the
main was imported from (`alias::program` in a diagnostic, the group
of the one member `alias::*`), and a group a policy seed's
constitution leaves open is answered by that seed's declaration, never
the importer's; one that seed does not declare is an unknown-group
error, whatever the importer declares. Its clauses, inline or
adopted, report as `alias::claim`, as a library-tier clause does, so
an importer adopting the same constitution keeps both, and two imported
applications may each state a law of one name, each judged in its own
world. A test
that plays an application's peers therefore holds the application's
law, and a test of an application that breaks it still fails. (The law
used to be judged as the importer's: a peer test broke it, an
application declaring its open groups could not be tested through an
import, and a test of an application whose own code broke its law
passed.)

Its world is its seed and the seeds that seed imports, transitively,
as the load resolved them (GH #2255). An interface call its clauses
reach dispatches only over the implementations that world declares,
or the stdlib does: one that only the importer, or another imported
main's seed, declares is no alternative there. The same holds for the
owner a locus literal's build may bubble to: another seed's `accept`
admitting a locus the main builds is no owner in the main's world
(its own `accept` is). `forbid reaches`
narrows a dispatch at a call site of the program and inside a stdlib
body (`std::http::Router`'s dispatch to a `RouteHandler`) alike;
`bound` narrows one at a call site of the program (a stdlib body that
dispatches to a program's handler loops, which `bound` reads as
unbounded in the main's own world too). A test that runs two
applications side by side, sharing an interface, therefore holds each
one's law over its own handlers: `a`'s `forbid reaches(program,
touchy)` is not violated by `` `a::main` -> `i::Runner::go`
-(dispatches i::H.handle)-> `b::BH::handle` `` when `b` is the other
application, and is when `himpl::LH`, declared by a library `a`
imports, is the handler, built or not, as `a` checked alone has it. A
law the importer states or adopts is the closing world's, whose
dispatch takes every implementation. A load that records no seed
graph (a program a test built in memory) narrows nothing. (The
dispatch used to range over the importer's whole world, so a test
running a second application beside the first failed the first's law
on the second's code.) Not narrowed: bus deliveries, calls through a
function value, and an implementation a library both applications
import declares, which is in each one's world whichever builds it.

## Constitutions — one authored claimset, many closed worlds (GH #409)

A **constitution** is a named claimset declared outside any main and
adopted by entrypoints with `adopt NAME;` inside a main-locus
`claims { }` block. It is not a new quantification horizon: every
clause is evaluated in the adopting main's own closed world, exactly
as if written there. Authoring is shared, evaluation is not.

- **Placement.** `constitution` is top-level only. `adopt` is legal
  only in a MAIN-LOCUS `claims { }` block — adoption is what fixes
  which world the clauses are evaluated against, and a library seed
  closes none. `adopt` inside a `constitution` is a parse error;
  claimsets compose with `extends`.
- **Composition is union.** `extends A, B` contributes A's and B's
  clauses. A derived constitution may ADD and may not REPLACE: a
  claim name declared by two constitutions in one adopted set is an
  error naming both origins, as is a local main clause shadowing an
  adopted one. This is what makes weakening *unexpressible* — a
  stricter bound is a second named claim that coexists with the
  inherited one, and both are checked. Deciding whether a replacement
  strengthens or weakens would require proving implication between
  claims, which fails open when it is wrong.
- **Duplicates within one constitution are an error.** Diamond
  duplication is resolved by constitution-level traversal, so a
  repeated `(origin, claim name)` can only be two clauses declared
  under one name — silently keeping the first would leave law the
  author wrote unchecked.
- **Diamonds dedup by ORIGIN.** Two constitutions extending a common
  base contribute the base once. Dedup is by originating
  constitution, never by claim name: deduping by name would swallow
  the genuine two-origin collision the union rule depends on.
- **Cycles** in `extends`, unknown constitution names (with a
  did-you-mean), and duplicate constitution declarations are errors.
- **Groups are not implied.** A constitution names group vocabulary,
  and every adopting entrypoint must DECLARE those groups — but for the
  built-in `program` and an inline `avoiding std::m::*`, which no one
  declares (§ Claims). An
  undeclared name is an unknown-name error, not an empty set;
  `may_be_empty` applies only to a group that is declared and
  resolves to zero members. An entrypoint lacking a component
  therefore writes `group thing = { } may_be_empty;` rather than
  omitting the declaration. This is what a POLICY seed is — a seed
  that declares no `main locus`, so its constitutions are adopted
  elsewhere and their open names are the adopter's to answer. A
  constitution declared by a seed that DOES declare `main locus` can
  be adopted by nothing but that main, so its vocabulary is its own
  seed's and an undeclared name there is that seed's error wherever
  it is compiled from (GH #774, above).

### Identity

A constitution's **display name** is flat and unmangled so
diagnostics cite it as written. Its **identity** is the digest of its
normalized closure — its own `(name, rendered form)` pairs, sorted,
plus its **deduplicated** bases' digests, recursively. `extends A, A`
and `extends A` evaluate identically, so they must digest identically.
Two declarations are the same constitution iff their closures agree.

Identities come from the adoption **traversal**, not from inspecting
which claims were emitted: a constitution that contributes no clause
of its own (`constitution Dev extends Base { }`) has a meaningful
closure and must still be compared. An evaluation reports both its
`roots` — the constitutions named directly, by source `adopt` or by
environment binding — and the `closure` those roots reach.

The distinction is load-bearing across entrypoints: two seeds may
each declare `Core` with different clauses, so a binding by bare name
proves only that each entrypoint had *some* constitution called
`Core`, not that all were evaluated against one claimset.

### Adopting from outside the source

`hale check --adopt <constitution>` (and `hale build`, `hale run`;
`BuildOptions::adopt` for a library caller) adopts a constitution into
the entry's `main locus` for that command, exactly as `--env` adopts an
environment's: the same injection, evaluated in the same closed world,
in union with what the source and the environment already adopt. The
flag repeats. Adoption is by name, so one constitution adopted by the
flag and by `hale.toml` or by an `adopt` in the source is adopted once,
and its clauses are checked once. A name nothing declares is refused as
an unknown constitution, as a misspelt `adopt` is. A seed with no entry
(no top-level `main locus` of its own) is refused: `adopt` is legal only
in a main locus's `claims { }`, because a constitution is evaluated in
the world a main closes, and a seed that closes none would otherwise
pass with the law never applied.

**`std::law`** holds the stdlib's standard constitutions. One is adopted
by its path (`--adopt std::law::Standard`, or `constitution =
"std::law::Standard"` in an environment) with no import, and its source
(`crates/hale-stdlib/hl/law.hl`) is loaded only when one is adopted, so a
program that adopts none loads and checks nothing more. A `std::…`
name the module does not declare is refused by name, with the ones it
does. Its diagnostics point into that source as `/<stdlib>/law.hl`.

The source names one by the same path (GH #2229): `adopt
std::law::Standard;` in a main's `claims { }` is the flag, and
`constitution Mine extends std::law::Standard { … }` composes its
clauses into `Mine` as any base's are. Either loads the module as the
flag does, and a name it does not declare is the check's unknown
constitution, at the name. Only the stdlib's constitution takes a
path: another seed's is named bare across the import (`extends Base`),
and `extends pol::Base` is a parse error saying so.

| Constitution | Clauses |
|---|---|
| `std::law::Standard` | `logs_structured: forbid reaches(program, effects(stdio)) avoiding std::log::*;`: a program writes to standard output or standard error only through its logger (#1591). The stdlib's own lines are written through `std::log` (a binding that cannot be realized before the process exits, a role naming nobody, a listener's `ready_signal`), so a served program is judged by its own writes. |

### Deployment environments

`hale.toml` binds constitutions to deployment targets:

```toml
[claims]
base = "Core"                # every environment carries this

[environments.prod]
constitution = "Prod"        # …and prod adds this
entrypoints  = ["apps/riskgw"]

[environments.dev]
source_only  = true          # explicit: this environment adds none
entrypoints  = ["apps/riskgw"]
```

`--env <name>` injects the base and the environment's constitution as
if the source had written `adopt`. Binding here rather than in source
is what lets one entrypoint satisfy different claimsets in different
environments: it cannot write two conflicting `adopt` lines, but it
can be checked twice.

`--env <name>` reads the manifest that declares `[environments.<name>]`,
the one `--matrix` reads, not the nearest `hale.toml` (GH #2221). Every
manifest at or above the target is read, and one that does not declare
the environment is passed over, so a program with a manifest of its own
(for its `[deps]`) is bound by the workspace's environment, as the
matrix binds it. Where several manifests on the way declare it, the one
whose `entrypoints` list the target binds it; when more than one lists
it, or none does, the command is refused as ambiguous rather than one
picked. The base is that manifest's `[claims]`.

`[claims] base` is what makes "an environment may add law, never drop
it" true of the mechanism rather than only of `extends` — every
evaluation carries the base by construction. A workspace declaring
environments must decide about a base explicitly: either `base = "…"`
or `no_base = true`. An absent `[claims]` section is indistinguishable
from a misspelled one, and the intended baseline would vanish while
every environment still looked valid.

An environment naming no constitution must say `source_only = true`
for the same reason, and unknown keys in an environment section are
rejected.

The base is compared **workspace-wide** (`base::<name>`); an
environment's own addition is compared within that environment
(`env::<env>::<name>`). Keying the base per-environment meant two
environments with disjoint entrypoint sets never shared a comparison
key, so a base resolving to different closures in dev and prod went
undetected — the mechanism proved consistency *within* each
environment and nothing about the base being shared.

`--env` requires its target to be an entrypoint, whether or not the
environment contributes any constitution: an environment binds law to
a deployment target, and a `source_only` environment with no base
would otherwise check a library and report success. An entrypoint is
a seed with an entry, its own `main locus`
(`spec/semantics.md`, "The entry locus"): a seed whose only `main
locus` is an imported library's is refused as a library is, and `--matrix` does not count it among the
entrypoints it requires an environment for.

**Roles (GH #1109).** `[environments.<name>.roles]` is the deployment's
record of who holds which role: `role = ["uid:1000", "gid:20",
"user:grace", "group:ops", "*"]`, one key per role the entrypoint
declares (`spec/types.md` § "Roles"). A key that is not an
identifier, a member spelling outside those five, or an account name
outside letters, digits, `.`, `_`, `-` and `@` (the table travels as
one line, so a name may not carry a separator) is a manifest error. `--matrix` proves, per (entrypoint,
environment) pair, that every role the entrypoint declares is mapped
there (`[]` says explicitly that nobody holds it), and that nothing is
mapped that the entrypoint does not declare: an omission is
indistinguishable from a mistake, and a misspelt key would otherwise
map nobody quietly. Since R4 (GH #1417) the compiler does not bake the
section into the program: a served surface's role source is the one its
serve site names (`spec/api.md` § Identity sources), and the stdlib's
`std::api::StaticRoles` takes its table as a param or, at run time, from
`LOTUS_API_ROLES`. `hale check --env <name>`, `hale build --env <name>`
and `hale run --env <name>` adopt the environment's constitution, a
stdlib one (`constitution = "std::law::Standard"`) included.

Combinations that cannot be honoured are rejected rather than
ignored. `--matrix` runs many evaluations, so a per-evaluation
artifact flag (`--dump-topology`, the `--check-*` baselines) has no
single artifact to emit or gate against; and `--env` / `--workspace`
alongside it would select nothing the matrix does not already
enumerate. `--env` with `--workspace` is likewise rejected: a
workspace sweep includes libraries, and an environment binds law to
an entrypoint.

A constitution required by the manifest has no source `adopt` line,
so a diagnostic about it names the environment and the manifest
rather than pointing at a main locus that mentions it nowhere.

A constitution's identity does not depend on the import alias
through which its seed was reached: the same policy seed imported as
`pol` in one entrypoint and `plc` in another is one identity.

`--matrix` checks every declared (entrypoint, environment) pair. It
does not short-circuit; the exit status reflects every pair. An
entrypoint in no environment is an error, and a seed that fails to
PARSE is an unknown entrypoint rather than a non-entrypoint —
otherwise a syntax error would erase a seed from coverage. Within one
environment, all entrypoints must resolve each constitution to the
same closure digest.

A listed seed the check refuses (one with no entry: a library, or a
seed whose only `main locus` is imported) is
reported by that refusal alone, and its pair fails. It has no
entrypoint for the environment's roles to be mapped to, so no role
coverage is reported for it, and a constitution it can never deploy
under takes no part in the closure-digest comparison. A pair whose seed
loads but fails to typecheck keeps both: its role coverage and its
constitutions' identities are read from what it declares, whether or
not it typechecks.

The artifact records three things: per-claim `source` (where this
clause came from), and an `evaluation` section carrying the
`environment` label plus `roots` and `closure` with their digests
(which deployment this run certified, and under what law). All are
inside the integrity-covered body — an evaluation context editable
after the fact would certify nothing.

### Source maps and model semantics (GH #408 Phase 0)

Spans in the artifact are **file-local**, resolved through a
`sources` table:

```json
"sources": [{"id": 0, "path": "apps/api/main.hl", "digest": "…"}],
"provenance": { "decls": { "App": {"source": 0, "span": [36, 39]} } }
```

They were bundle-global byte offsets — an artifact of concatenating
the seed's files, meaningful only inside the process that produced
them. A consumer composing artifacts from separately compiled
applications cannot turn `[1204, 1231]` into a location, so no
cross-artifact witness could say where to look.

Every path is relative to one root, and no path is absolute. The root
is the **workspace** — the nearest ancestor of the target holding a
`hale.toml` — when every source is under it, and otherwise the deepest
common ancestor of every source: an application in `app/` with its own
`hale.toml` importing `../lib` names its files `app/main.hl` and
`lib/…`. Paths are canonicalized before being made relative, so a
target typed relative to the working directory is named as one typed
absolute. Both matter: an absolute path makes the artifact
machine-specific, and rooting at the target alone leaves an imported
seed — which usually lives outside it — absolute anyway. The artifact
must be byte-identical for the same sources regardless of the working
directory it was produced from or the place the tree is checked out,
because comparing two of them is the point.

The source map is the program's one naming of its files: the
execution identity a recording carries frames these paths, in the
map's order ([runtime.md § Replay](runtime.md)).

Each source carries a content digest, so a consumer can tell whether
two artifacts were built from the same text, and can catch a stale
artifact paired with edited source, without the source being shipped.

A span the map cannot place reports `"source": -1` rather than being
attributed to the nearest file: an unplaceable location is more
useful than a confidently wrong one.

**`semantics`** is a version distinct from `schema`. Schema says a row
has these fields; it cannot say that "an interface dispatch fans out
to every conformer" or "unknown implies violation" were the rules in
force when the rows were produced. Two compilers agreeing on the
schema and disagreeing on the semantics would compose artifacts into
a model neither would certify, with nothing in the document revealing
it. A consumer that does not recognise the value must refuse rather
than assume equivalence.

## Proof requirements in a claims block

A named `require` sentence selects a property using the existing group
and topic vocabulary. The predicate words are contextual. The grammar
is `proof_requirement` in `spec/grammar.ebnf`. Adopted constitutions and
library claims resolve their group and topic operands in the closing
world. Parameter and field names are local to members. A specification
name denotes an outstanding obligation. Naming it confers no evidence.

| Sentence | Meaning and admission |
|---|---|
| `require ensures(all G, P)` | Each result and its inputs satisfy the Boolean formula P. |
| `require equivalent(G, H)` | Two singleton groups return the same value for every positional input of the same arity. |
| `require refines(all G, spec)` | Every selected implementation returns the result of the named Hale definition on every input of the same signature. |
| `require noninterference(all G, secret)` | Any two inputs differing only at the named parameter give equal returns. This observation excludes time, memory traffic and other traces. |
| `require invariant(all G, P)` | The formula holds at initialization and is preserved by every write. A primitive unsigned field proves a nonpositive lower bound by its range. |
| `require preserves(all G, P)` | Every assignment satisfies P over the states immediately before and after it. |
| `require terminates(all G)` | Each invocation finishes in a finite number of abstract expression steps. For a function with fixed array parameters this includes that every subscript is inside its array, on every path and for every input. |
| `require deadlock_free(all G)` | No invocation can wait. This sufficient condition covers the straight-line fragment. General blocking needs a wait graph and blocking semantics. |
| `require exactly_once(topic T, topic U, id)` | Each accepted request has exactly one corresponding outcome across retries and recovery. Both topics must be keyed by the named field with matching types. Identity, acknowledgement and recovery histories remain required. |
| `require exactly_once(topic T, topic U, id, session)` | The first successful delivery for the selected identity produces one reply. Duplicate deliveries produce none in this worker incarnation. |
| `require linearizable(all G, Spec)` | Concurrent histories must agree with a legal sequential history respecting real-time order. The sequential specification is a checked Hale update function. |
| `require constant_time(all G, secret)` | Varying that parameter must preserve the observations of a target leakage model. This requires paired machine traces. |
| `require step_bound(all G, n)` | At most `n` source steps per invocation of each selected function. Linked replay independently checks the same bound on decoded instructions. |
| `require deadline(all G, n ns)` | Each invocation must finish within a positive literal number of nanoseconds. This requires target costs and scheduling bounds. |
| `require theorem(P)` | A standalone mathematical proposition, checked on request with `--lean-derive`. |
| `require theorem(all G, Lemma)` | The compiler proves that the named Boolean Hale function holds on the inputs and return of each member. |

`theorem` resolves a non-fallible free Hale function with a single pure
Boolean expression over `Int` arguments. The last argument receives
the result, earlier arguments receive the inputs by position. Helpers
use the same checked expression semantics as `ensures`. An unsupported
body leaves the claim open. Neither proof scripts nor external axioms
are accepted. A linked theorem applies that expression to the
return word obtained from the actual bytes.

The `session` profile requires two distinct locally routed topics,
unbounded queues, one static receiver per topic and a request publisher.
One private serialized handler is the only reply publisher. Its delivery
transition must have the only output on the reply subject, at the actual
reply site and at most once per invocation. Constructor overrides,
external writes, other entry paths, open populations, remote bindings,
failure handlers and unmodeled transitions block certification.

* For a single literal `Int` key, both endpoints and the request sites
  must agree on the key. The handler returns early if its private Boolean
  ledger is set, publishes a literal reply with `or raise`, and sets the
  ledger.
* To accept all `Int` keys, both topics use `on_unmatched: fallback` and
  a single `where key == _` subscriber. A delivery reads a private
  non-evicting set or map. The projection walks both outcomes of the
  membership test, using the resolved form methods and collection index.
  A hit exits without effects. A miss must publish once before inserting.
  The lookup operand, reply correlation field and inserted index must
  each come from the same incoming correlation field. The private
  collection starts empty. No other reader may escape with its handle.
  Request expressions can supply any Int, including negative values.
  The unbounded profile assumes successful storage and dispatch with
  live subscribers. Its storage grows with distinct keys.

The dynamic evidence carries the request publication sites, both
subscriptions, reply site, handler identity and ledger projection.
`HaleHistory.Keyed.Checked` proves the three key equations and the
same-key and other-key effects of each step. A single shared history
and the global publication stream are represented newest first.
Restricting this history to any one key and filtering the actual
reply stream gives the one-key observation. Lost acknowledgements
clear only their own acknowledgement. Restart clears all volatile
acknowledgements. A retained collection and an atomic commit are
separate storage properties. `KeyedHistory.lean` proves the relation
to the single-key semantics by induction. Source extraction, the
resolved form operations and the dispatch assumptions are trusted.
A linked wrapper needs its own check of those operations.

The unit of identity is the correlation key throughout a session. The
observation is a successful reply publication, independent of downstream
processing. A successful handler transition commits the publication and
ledger update together in this model. A refusal before commit produces
neither. Acknowledgement, loss of acknowledgement and resumption keep
the ledger. Lean proves by induction over arbitrary finite histories
that replies are empty before a successful delivery and contain exactly
the selected key once thereafter. An acknowledged result must have
been published. This safety property assumes serialized non-reentrant
handling. It excludes a crash inside the transition and makes no promise
that delivery eventually succeeds. Replacement of a worker starts a
new session. The unqualified law includes recovery across restarts and
is refuted for this volatile worker. Other recovery mechanisms remain
uncertified when the projection cannot establish their behavior.

For the same handler, Lean also classifies recovery under two explicit
storage properties. Do completed markers survive replacement? Can the
reply become observable before its marker commits? A restart loses the
acknowledgement, and a crash at publication counts as a visible delivery.
For all finite histories of those events and the session events,
`recoveryOnce` holds exactly when the marker survives and publication
is atomic with that marker. The positive direction reduces each
history to a session history. A delivery, lost acknowledgement, restart
and retry give two replies when the marker is volatile. A crash in the
publication gap followed by retry gives two even if earlier committed
markers are durable. This theorem classifies the storage model. It does
not grant a storage guarantee to the local bus.

For a recognized volatile handler and an unqualified law, the verdict
is `violated`. `Proofs.lean` includes a separate `counterexample_N`
showing both replies for the selected identity and refuting recovery.
The failed ordinal stays in `not_emitted`. No `c_N` is generated.

**Resolved arithmetic domains.** For an admitted scalar operation,
`analyses.proof_bodies.meanings` provides its function signature,
positional operands, operator, expression results and checked conversions.
The physical carrier describes width, sign and overflow. A named scalar
also retains its canonical identity, range, dimension, unit scale, origin,
frame and rounding information where applicable. Scale factors are exact
ratios. The model looks up product fields and collection elements without
erasing their types. An unknown slot supplies no equality evidence.
An exported function can have these rows even when there are no claims.
Reading rows does not start proof search or invoke Lean.

| Input | Evidence available in this profile |
| --- | --- |
| `Int` | Existing signed 64-bit word obligations, including wrapping arithmetic. |
| Linear `quantity Int` | Same-denomination additive bodies and claims using parameters, zero, negation, addition, subtraction and comparisons. The proof retains the dimension and unit, relates the counts to rational readings, and characterizes when addition and subtraction are exact. |
| Conversion between linear quantities | A checked narrowing by an exact factor `1/d`, with zero offset, `2 ≤ d < 2^63` and `half_even`. Both direct conversion and a change of unit followed by a checked count-preserving widening are supported. |
| Unrestricted `distinct Int` | Session identity, routing and equality as described below. No arithmetic follows from this representation. |
| Records, monomorphic enum variants and collection elements | Field and payload domains retain their nominal identity. A variant lookup is scoped to the declaration and the selected case. A recursive field refers to its declaration. The lookup alone proves neither which case is active nor how the target represents the tag. |
| Points, frames, other carriers and range constraints | Metadata alone gives no new arithmetic proof. Existing independent claims retain their own rules. |

`HaleIR.Quantity.Accepts` compares a source and a target reading in the
same dimension. The absolute error is at most half a target unit. At
either endpoint the target count must be even. `Converts` proves that
the signed implementation is defined for every input and that this
relation determines its result uniquely. The comparison is independent
of which conversion spelling produced the operation. No claim follows
about a different rounding rule or an unchecked cast.

The projection trusts the resolved declarations, the typed expression
and conversion rows, and their association with source and function IDs.
It checks the operator, parameters, conversion paths, policies and domains
before reusing projected arithmetic. Separate evidence must connect
the source operations to linked instructions on each target.

**Named session identities.** The per-key set and hashmap rules accept
an unrestricted `distinct Int` when both topics, the request handler,
the listener and the pool index resolve to the same key domain. Each
publication must carry that domain in the application model. An untyped
integer interval or set of integer literals supplies no nominal evidence.
The lookup, reply and inserted index must each copy the incoming
correlation field, possibly through an immutable local. A second field
of the same type can carry a different key. Explicit relabeling in the
handler leaves this rule open. A caller may construct an identity from
outside input before publication. A subscription capturing a receiver
field as its key must respect the resolved key domain. A field of another
identity type cannot act as the key merely because it has the same width.

`HaleHistory.Keyed.Identified` indexes the history by the canonical
identity name. Its `raw` component checks the three selectors over all
64-bit words. Its `faithful` component proves that comparing those words
is equivalent to comparing the corresponding identities. The typed
projection preserves the reply and acknowledgement observations for
every finite interleaving of keys. A step on any other identity leaves
the selected observation unchanged. The unqualified law still has a
typed restart counterexample for every key.

For every accepted per-key handler the compiler emits
`record_handler_N` and proves `records_N` from the individual guard,
published fields and inserted index. `HaleHistory.Keyed.Records.Projects`
quantifies over arbitrary request fields, including fields with the
same type as the key. Observing the full-reply store at its keys agrees
with the existing key transition after each invocation and over every
finite history. Filtering the replies by any key gives either no reply
or the complete projected reply computed on the **first** delivered
request for that key. A retry can change other request fields but
cannot replace that reply. For example, switching lanes from 2 to 9
on a repeated order leaves the destination at 2.

The claim theorem depends on this projection and retains the existing
`Checked` or `Identified` type. A program which computes a different
destination may still meet exactly-once correlation. Its full reply
projection changes. The proof observes fields by name, independently
of record storage order. It observes the stored row only at its index.

The source boundary includes resolved type declarations, publication
domains, field reads, call targets and the private ledger projection.
The theorem begins at request delivery. Parsing, host inputs, runtime
collection implementations and machine-code correspondence require
separate evidence. `tests/lean/verification/identity_session.hl` exercises
a native map with a second request ID and an unrelated lane ID.
`identity_wasm.hl` uses a set and a forwarding method. Its JS host
supplies a signed high word and an unsigned low word, each 32 bits,
for exact transport through the JS number interface.

`linearizable` accepts a closed serialized locus with exactly one
signed field and one unit method that updates it once with an `Int`
argument. The reference function takes the previous state and argument
and returns the next state. Hale checks equality of the transitions,
then lifts it to equality of every prefix state on all finite histories
of completed operations. The order of the writes is the witness.
Each write occurs between its operation's invocation and completion.
Therefore a call that completed before another started must precede
it in this order. Serialization of the locus, the atomicity of the
model write and the correspondence of calls to writes are premises.
This profile excludes concurrent access through aliases, reads with
responses, incomplete operations and multi-write implementations.

A `step_bound` takes one positive literal. The compiler counts nodes of
a straight-line return expression, including each input occurrence and literal.
An expression with five nodes needs at least five source steps even when
the target fuses it into a single computation. Source and artifact checks
are independent. No device speed or scheduler assumption enters the count.

The deadline can carry explicit assumptions as `require deadline(all G,
500 ns, cost(2, 10))`. The positive step bound and nonnegative scheduling
allowance are both in nanoseconds. Without them a deadline remains open.
The source checker counts nodes of the return expression.
It requires `delay + step * nodes ≤ limit` over unbounded naturals.
The constant-time source check requires that expression's control
projection to yield the same trace for arbitrary guard outcomes.
Both checks reject unsupported entries. For linked timing, see below.

An invalid
operand produces `invalid`, a separating input produces `violated`, and
missing evidence produces `uncertified`. All three fail verification.
An empty selection cannot prove a universal requirement. Every member
must be covered, including members with no supported body.

For `refines`, the reference operand names an ordinary free function
in the declaring seed. The same binding rule applies to the sequential
body in `linearizable` and the predicate in `theorem`. Importing a seed
cannot supply a missing definition, even when the importing program
declares a function of the same name.

The implementation group in `refines` must be nonempty.
The scalar fragment has positional `Int` inputs and an `Int` result.
A value-level `if` can appear inside a word expression. Its condition
and its two value arms may use locals, literals, supported primitive
operators and nested choices. Each arm must contain exactly one value.
Calls, memory operations and statements inside a choice need separate
evidence of their control flow and remain unsupported here. This keeps
conditional work out of the sequence of unconditional actions.
Different arities are invalid. A missing body, an unresolved reference
or an unsupported operation leaves that claim uncertified. A differing
result on even one input violates the law. There is one verdict for
the whole group.

**Sampled observations of additive refinements.** When
`--lean-derive` emits the derivation, the compiler also checks scalar
`refines` references for running totals. A qualifying argument occurs
once along each result path through addition, the left side of
subtraction or a conditional with a guard independent of that argument.
No other operation may use the argument. Discovery proposes a position
`i`. Lean checks the original reference term with `HaleIR.eval` and
proves that replacing input `i` by any word `a` adds `a` to the result
at zero. A failure to find such a position leaves the original refinement
law unchanged.

For each discovered position, `Proofs.lean` includes
`c_N_sampling_i` with type `HaleIR.Sampling.Image`. The manifest's
`sampling` rows record the source ordinal, position and assumptions.
These additional roots are included in `ingest-lean` coverage without
increasing the number of claims or the linked count.

For each listed row, package ingestion requires a direct dependency
from `c_N_sampling_i` to `sampling_evidence_<digest>`, the theorem
that applies `HaleIR.Sampling.checked` to the refinement. The digest
is lowercase SHA-256 of the UTF-8 prefix `hale:sampling:v1:` followed
by the complete compact JSON row with object keys sorted recursively.
Array order matters. Before folding imports, the importer checks the
claim and range dependencies and the supporting theorem arguments.
It independently validates the reported assumptions and observations
against the contract schema used for emission.

The importer also asks Lean to compare the inventory with the compiled
definitions and theorem types. This includes the signature, chunk bounds
and membership, header code points, loop extents, draw count and domain,
update and accumulator, source binding count and printed slot, variance,
visibility counts, depth bound and camera geometry wherever present.
Changing the same header in both the source and the sweep still fails
if it differs from the reported lines. The comparison runs only for
packages with sampling rows. Any disagreement stops coverage generation.

Regenerate older sampling packages with `--lean-derive`. Source
extraction remains a compiler obligation. The manifest selects the roots,
and successful ingestion does not authenticate source files, establish
the random generator law or discharge host and backend premises.

* An observation is one complete input vector. The evaluator overwrites
  the running total at every call. The signal is the signed result of the
  reference at zero. Folding any group member over any finite batch from
  any seed yields the seed plus the sum of the signals modulo 2^64.
* A partition can reorder the batch, preserving multiplicities. When
  each chunk's final sum from zero fits a signed word, widening the
  results and combining them exactly recovers the mathematical sum.
  Intermediate word sums may wrap. Single-element chunks always qualify.
  The ideal estimate divides by the positive sample count in exact
  rational arithmetic.
* Each pixel and channel has a fixed nonempty finite list of observations.
  The target value is the mean signal over that list, counting repeats.
  For `n > 0`, the law averages over the full product distribution of
  independent uniform draws of list positions with replacement. The
  expected estimate equals the target, the mean squared error equals
  the population variance divided by `n`, and expected absolute error
  tends to zero. These statements concern the specified distribution.
  The compiler does not certify a source of randomness.
* `HaleIR.Sampling.Close` relates observations of a backend to the
  implementation estimate. Each pixel and channel must succeed on every
  supported input batch with absolute error at most a nonnegative
  tolerance `d`. The partition theorem transfers this to
  `HaleIR.Sampling.Allowed`, expressed against the reference. Missing or
  failed observations violate the relation. Mean squared error is at
  most `2 * (variance / n) + 2 * d²` without any independence assumption
  on numerical errors. If the tolerance tends to zero, expected
  absolute error tends to zero too. A fixed positive tolerance gives
  only the finite error bound.

**Checked chunk capacity.** For a scalar sampling proof, discovery can
use a second proved claim with one universal result and a pair of
inclusive comparisons against signed constants. The comparisons must
bound exactly the same word from below and above. The compiler sets
the accumulator of a selected member to zero and removes additions
and subtractions of zero. It matches the remaining word to the bounded
term by positional renaming, preserving repeated arguments. This can
match a call whose parameters were reordered during projection.

A match emits `c_N_sampling_i_capacity` and records the proof, source
range ordinal, member, endpoints and `max_chunk` in the sampling row's
`capacity` field. Lean checks the selected member against the model and
the refinement, applies the independent bound theorem, and checks both
endpoint products. For a signed lower bound L and upper bound U, the
chosen limit K satisfies

```text
-2^63 <= K * min(L, 0)
          K * max(U, 0) < 2^63
```

The count is capped at 2^64 - 1 even if every contribution is zero.
Every zero-seeded batch of length at most K has a representable signed
sum. The same holds for each prefix. A segmentation with this length
bound and a permutation of all samples satisfies the exact partition
requirement. The caller still must establish the segmentation, its
lengths and exact widening. An unavailable or unrelated bound leaves
the original fold and expectation proofs intact.

Source extraction, scene selection, actual sampling, target arithmetic,
the batch driver, image encoding and the link to the backend remain
outside this model theorem. The typed expression, the folded calls and
their observations are checked separately from those obligations.

**Sampled commands.** The optional `sampling[].output` record is
available only if the compiler projects the whole body of an ordinary
command. The projection starts with an optional sequence of literal
`println` calls and follows zero-based ranges in source order. At each
coordinate, a zero-initialized word accumulates the results of a
positive fixed number of calls. Each update consumes a fresh
`std::rand::next_int` with a fixed positive upper bound. The arguments
can use pure word expressions over the draw and coordinate indices.
The accumulator is passed unchanged in its inferred position. The
iteration index cannot be observed, and the final statement prints
the accumulator once. Call identities come from the type checker.
Unprojected commands leave any independent refinement, exposure
statistics and capacity theorems available.

`HaleIR.Sampling.Sweep` records the index space, argument expressions,
resolved member and draw contract in the application model.
`c_N_sampling_i_output` is a replay root of type
`HaleIR.Sampling.Rendered`. Its checked premises include a capacity
proof covering the draw count and membership of the actual callee.
The kernel evaluates the arguments and the selected update body. It
proves exact signed totals for every input tape of the required shape.
`MatchesOutput` observes the whole ordered list of printed lines,
including literal lines and repeated observations. A failed execution
has no successful observation. The theorem preserves the prefix lines
as data. Interpreting a header as metadata for an external image
format requires a separate format check.

The optional `c_N_sampling_i_command` theorem checks the typed entry
against that sweep. In `HaleIR.Sampling.Command.Source`, a header print
retains its string or signed literal. Each nested range has its own
bound. Inside the ranges, a mutable word starts at the source initializer.
A counted loop introduces the actual counter and retains local expressions
on either side of the draw. Slots follow lexical order. The assignment
contains the resolved body and *all* of its original operands, including
the running word. A final signed print reads the designated word slot.

`Command.Projects` proves that exactly the valid tapes can supply the
entry. On those tapes it preserves request order, returned draws and
printed lines. `Command.Executes` uses the same driver and result type
as the ordered trace. Its outcomes agree with the specification even
when a driver refuses a request and changes its state.
`Command.Projects.histories` proves that successive invocations on
a valid multi-frame tape produce exactly the records consumed by
the numerical reader, including any stopped frame. Tape rejection
is distinct from a host refusal on a valid tape. The proof is by
induction over the nested ranges and the iteration count. At every
iteration the kernel checks the arguments obtained by evaluating the
lexical bindings against those of the closed reduction for arbitrary
coordinates, counter, draw and accumulator.

This check caps the combined number of axes, bindings and arguments at
128 and charges 32,768 nodes for local terms and their substitutions.
An unsupported substitution or a limit leaves just `output.source`
open. Resolution of typed calls, extraction of pure word terms, matching
the supported statement forms and serialization remain trusted.

**Commands with several workers.** The projection also reads a `main`
that only starts a main locus whose fields are one collector and any
number of workers. A worker's `run` visits zero-based ranges, takes the
draws of a cell in one loop, and sends one message with the cell's
coordinates and the total of those draws. The collector's one handler
adds the total to the cell its index expression names, counts the
message, and prints the header and all cells in order at a literal
count. Range ends and coordinates can use a worker's own `Int` fields,
which the start sets to literals and nothing assigns. The topic is
unkeyed and unbounded, and its payload has only `Int` fields. Workers
may be `pinned` or left on the main thread. The collector may not be
`pinned`. Anything else in these declarations leaves the command
unprojected.

The sweep of such a command is the one whose rows are the collector's
cells in order. `output.source` is open with the reason
`several_workers`, and there is no ordered trace or frame record,
because the calls have no single order. `output.crew` names
`c_N_sampling_i_crew`, of type `HaleIR.Sampling.Fleet.Renders`:

* The kernel evaluates the partition. Every message goes to a row of the
  sweep, the draws of the messages for a row add up to the sweep's, and
  the collector prints at the number of messages there are. A cell can
  belong to one worker, or several can each do a share of its draws.
* A worker's step sees a cell only through the coordinates it sends, for
  arbitrary loop indices, counter, draw and running total. So the
  reduction at a cell does not depend on which worker does it.
* `HaleIR.Sampling.Fleet.Step` lets any worker draw or send next, and any
  message in flight be the next one the collector takes. In every state
  reachable in any such order there is no image yet, or there is exactly
  one. That image is the reference's output for a valid tape. The tape
  gives each cell the answers its workers took for it, and every message
  was used once.

Which answer of the shared generator a cell gets depends on the order,
so two runs may print different allowed images. The theorem fixes the
image as a function of the answers. Its assumptions about the runtime
are that each worker runs once, successful draws are below the bound, a
message reaches the handler unchanged and at most once, and the handler
takes one message at a time. That every message is delivered, and hence
that an image is printed at all, is not claimed. A `wasm32` module has one
thread and refuses `pinned`; the same workers without the placement have
the same theorem. This projection stops at 4,096 messages and three
coordinates.

With a linked file for macOS ARM64 or Linux x86-64, `command_rendered` is
about the code of such a command, where every worker is `pinned`. Its type
is `HaleRaster.Crew.Corresponds`, and `artifact.command.observation` is
`any_schedule_sampled_image`. The compiler finds the threads' entries,
the workers' `run` and the collector's handler by their symbols, and the
kernel reads each from its bytes:

* The entry of a thread stores the worker's fields and calls `run`. `run`
  is read with those fields. A cell is read with the answers of its draws
  as inputs, from each place where cells start: one for a loop, more where
  the compiler unrolled it. The code after a send is read as tests on the
  loop's words. This gives the messages of the thread, in order, each
  word as an expression over the answers. Each send has the topic's name
  and one subject number, by which the runtime finds the subscribers.
* The handler is read as adding one word of a message to one cell,
  counting the message, and printing the header and the cells at a count.
* `crew_thread_i` compares a thread with its worker's task: the same
  cells, each answer used once, and for every answer below the bound the
  reference's summand. Of a crew whose code is integer arithmetic it is
  `HaleRaster.Crew.WorksInteger`, which also has no cell compute in
  binary64. `crew_collector` compares the handler with the
  source's. `HaleRaster.Crew.certified` concludes that every image these
  threads and this handler can print, in any order of their steps, is one
  the reference allows.

`artifact.command.code` names the functions that were read, the places
where cells start and the subject number. An audit with `--artifact`
finds the code, the data and this row again in the file. `requires` lists
what is assumed of the rest of the program:

* `main` starts each of these threads once, on its own locus, and
  registers this handler alone under that subject number, on a collector
  that is zero.
* The send service delivers a message at most once and unchanged, with
  the queue, serializer and flags the code gives it. Those arguments are
  not compared with anything. The handler takes one message at a time.
* The runtime services around these steps, with the arguments they are
  given, leave the words of a worker and of the handler alone.
* The process is not asked to drain before the image is printed. A worker
  tests the runtime's draining flag between draws. If it is set in the
  middle of a cell, the worker sends the draws it has added so far and
  stops, and when that was its last cell the printed image can be one the
  reference does not allow.

The code that starts the threads, what a thread does after its last
message, and the delivery of every message are in `open`. Code the readers
do not follow leaves the command open with a reason. On these targets
that includes workers without a thread of their own.

On `wasm32` the workers have no thread. `main` makes each one's locus and
runs it to its end before the next. `command_rendered` has the same type
and the same `observation` there, and says the same of every order of
steps, of which this module takes one. `HaleRaster.Crew.Linear` reads a
function of the module as code over registers: its locals, the slots of
the operand stack, and the arguments and the result of a call. The same
readers then give a worker's messages and the handler's sum and print.
The compiler supplies names and the layout of the loci. The functions, the
branches, the texts and the places where cells start are found in the
module by the kernel. `crewMain` is what `main` does up to the first time
it drains the bus, and these are read from its code, not assumed:

* It starts exactly the source's workers, once each and in order, with the
  words it stored in their loci. That code is in no loop, so it runs
  once, and the code of `main` after it calls no worker's `run` directly
  and nothing through the table. What `main` does after its first drain
  is open all the same.
* It registers one handler, which is this one, under the number the
  workers send to, and the code of `main` after it calls the registration
  no more.
* The collector's cells and its counter are zero when the first worker
  starts, and `main` writes nothing to the collector after that. It
  stores nothing over the module's data.
* Every address it forms is one the machine has: a 32-bit sum wraps, so
  an address of the image stays below 2^32 and a distance from a block or
  the frame below 2^24, in a memory of at most 2^31 bytes. The shadow
  stack starts at `global 0`'s initial value, at or above the end of the
  static data, and the heap at `__heap_base`, at or above the stack and
  within the memory.
* Each write it makes lies in its own region. A write to a block lies
  within the size its allocation asked for, a literal below 2^31. A
  `memset` or `memcpy` to its frame lies between its stack pointer and
  the frame's top, as a store does. A store to an address of the image
  lies below where the shadow stack starts, so below the heap, and clear
  of the module's data. A copy reads zeros only from its source block.

`requires` names what is left: that there is one thread, in no
cooperative pool, that the arena gives each block of the size asked
for to one owner, in the heap apart from the static data and the shadow
stack, that the shadow stack stays above the static memory, the data and
the zero-initialized globals `main` stores to, the send service, the handler
taking one message at a time, and the services leaving these words
alone. The rest of `main` after it first drains the
bus and the delivery of every message are in `open`.

For each coordinate, a fixed population consists of the integers from
zero up to the exclusive bound. The reference maps each integer and
the coordinate to a contribution. Statistical guarantees assume
independent uniform draws with replacement at this coordinate across
all frames. No independence between coordinates is needed. For F
positive frames of D draws each, split the tape into F consecutive
groups, execute the same word reduction on each, widen the printed
totals and divide their sum by F × D exactly. Each normalized pixel is
unbiased. The expected sum of squared errors over the image is the sum
of the population variances divided by F × D. The expected sum of
absolute errors converges to zero as F increases.

`WithinImage` accepts other decoded observations that succeed within
a nonnegative absolute tolerance d on every supported tape. The
theorem transfers that relation to the reference. For P coordinates
the expected sum of squared errors is at most twice the exact error
expectation plus 2 × d² × P. This statement does not require independent
rounding errors. A nonzero fixed display tolerance need not vanish.

For a chain of ordered comparisons, `c_N_sampling_i_visibility`
checks the alternatives at every coordinate and draw in the support.
The relation uses mathematical integers. It checks that every input
expression, guard operand, candidate and fallback fits a signed word,
including hidden alternatives. The first satisfied comparison wins.
The conclusion relates this selection to the exact contribution used
for the image. For `x < y` or `x ≤ y` the
signed margin is `y - x`. A zero margin satisfies only the closed
comparison. The manifest records how often
the first candidate, a later candidate or the fallback wins. Separate
counts report multiple satisfied comparisons and any zero margin.

A numerical implementation can supply the scores and candidate values
through `Visibility.Errors`. For each score, require exact agreement or
absolute perturbation strictly below the magnitude of the margin. This
forces exact agreement at tangencies. Selection is then identical. If
each selected value is within η of the exact value and normalization
and display add at most δ per pixel, `Certified.numerical` establishes
the image bound above with d = η + δ. All samples and pixels must be
present. The model imposes no particular mechanism for computing or
rounding approximate scores. When that total tolerance tends to zero
with more frames, `Certified.converges` preserves convergence of the
expected sum of absolute errors over the entire image.

The conditional interpretation in `c_N_sampling_i_depth` treats a layer
as a solid along the positive ray. At rational depth t, compare the
squared distance from its center depth with its signed margin, using
the layer's own strict or closed comparison. For projected spheres
the margin is r² − dx² − dy². The kernel checks the resulting equivalence
to the three-coordinate squared distance test. For other applications
this geometric interpretation is optional.

The compiler proposes a nonnegative upper bound B on every margin,
including hidden alternatives. The kernel rechecks it over the full
support. Let w be a nonnegative slab half-width with w² ≥ B. Assume
center depths at least w, in layer order, separated by more than 2w.
For example, the proof constructs equally spaced centers starting at
w + 1 with spacing 2w + 1. Each ray either misses every solid or the
selected layer has an intersection and all its intersections precede
those of all other layers. The selected value agrees with the signed
contribution in the output theorem. This relation uses solid membership
and requires no computation of a surface root. Interleaved depth ranges,
perspective projection and continuous pixel integrals need separate
specifications.

For a regular grid the compiler attempts an independent geometric
witness. The candidates are ordered integer factorizations of the
number of possible draws, one subpixel stride per axis. The last axis
varies fastest, for both pixels and their subpixels. For a signed
margin g and unit vector eᵢ, the candidate center component Cᵢ
satisfies `2 Cᵢ = g(eᵢ) − g(0) + 1`. The squared radius is
`g(0) + sum(Cᵢ²)`. The search requires at least two points per axis,
integer centers, nonnegative squared radii and constant layer values
and background. It checks every coordinate, draw and layer against
the candidate, even after an earlier success. It tries multiple grid
shapes within 262,144 work units, charging for every divisor attempted
and for support size times rank times one plus the number of layers.
The first complete fit supplies one possible scene. No uniqueness or
agreement off the finite grid is implied.

The kernel checks `c_N_sampling_i_scene` against the original expression.
Its `Camera` contains the extents, strides, centers, squared radii, tie
rules, layer values, background and a slab half-width w. The compiler
chooses the smallest integer w covering every radius. The theorem
checks coverage and supplies center depths w + 1, 3w + 2 and so on.
The camera layout and image relations require at least one spatial
axis with every extent positive. A header without pixels cannot
satisfy these relations by ranging over an empty grid.
At every supported position and draw the reconstructed contact scores
and values agree with the full list of alternatives. The theorem
certifies the frontmost intersection or miss, the ordered output
lines, the expected pixel values and the equality of squared image
error with the reduction proof. Expected absolute image error tends
to zero under the same sampling law, including for successful
observations with vanishing tolerance.

The optional `c_N_sampling_i_marginal` theorem takes a nonempty finite
population of seeds. Repeated entries have multiplicity. For each
coordinate, map the population to tapes of length n and supply a
permutation to a fixed number of copies of the Cartesian product of
the one-draw list with itself n times. `HaleIR.Sampling.Marginal.Histogram` expresses
this finite check. Its proof implies that every emitted tape is valid
and its expectation on every statistic agrees with the product law.
The number of independent draws required at one coordinate is the
number of frames times the number of draws per frame.

The population may vary with the number of frames. For example, four
draws per frame from four alternatives require support for 4^(4f)
different tapes at each coordinate after f frames. A deterministic
driver with a single initial 64-bit state and no fresh inputs could
supply at most 2^64 tapes, insufficient by nine frames. A backend must
justify its own draw law to transfer the expectation guarantee. Exact
per-tape results remain available independently of that law.

This suffices for the ordered single-frame observation and transfers
unbiasedness and expected squared error to normalized output over
the seed population. A constructed witness reuses a single product
tape across coordinates. No independence between coordinates is
needed. Numerical observations may depend on all seed state. The
`Reads` premise requires them to succeed at every supported seed and
pixel and differ from the exact camera average by at most a uniform
absolute tolerance. The aggregate squared error bound and convergence
of expected absolute error at vanishing tolerance apply to that
joint population.

The `substitute` field compares two commands certified independently
against one explicit camera. Require equal headers and draws per pixel.
Then the coordinate order, requested bound, valid tape set and ordered
outputs over every valid tape agree. Two commands can have the same
refinement and range claims while printing different headers. This
relation requires the separate camera proofs and interface equalities.
This successful-output relation also supplies the premises for
the ordered call comparison below.

The host theorem is conditional. A fixed finite seed space may
fail the multiplicity test even for one frame. For a nontrivial
draw domain it cannot cover all finite tape lengths. The limit
quantifies over populations indexed by frame count. The compiler
neither enumerates those populations during verification nor assumes
that a particular random generator satisfies the premise.

The object at `sampling[].output.visibility.scene` records the inferred
parameters or the reason reconstruction remained open. In particular
a failed fit does not affect the ordered comparisons, the independently
proved range or the statistical error law.

For each sweep projected from one loop, `c_N_sampling_i_trace` gives a
`HaleIR.Sampling.Host.Certified` contract. It uses the same update and
argument mapping as the image theorem. The required sequence is defined
by the header, ordered coordinates, bound, tape and specified signal.
Each draw precedes its coordinate's line. The full schedule contains
the header length plus the coordinate count times one plus the number
of draws per coordinate. Filtering the successful schedule for writes
recovers the command output. This proof uses no distributional or
geometric assumptions.

A backend supplies a `Host.Driver` over its own state and error types.
On a draw the driver sees the exclusive upper bound. On a write it sees
the requested text. A success commits the event, including the answer
from the tape for a draw, and advances the state. A refusal has its own
post-state and error. The `outcomes` field proves that running the
projected schedule gives exactly `Host.Observed` on the required
sequence. The `failure` field applies to every decomposition into a
successful prefix, one refused request and an arbitrary suffix. Only
the prefix is committed. A failed draw supplies no answer.

The manifest records this conditional result in `sampling[].output.trace`.
The host must bind successful draws to a valid tape, preserve call order,
write complete lines atomically and stop on the first error. A partial
run can use any valid tape extending the answers it observed. Byte
encoding, actual device behavior, runtime error handling and linked
execution remain open. For substitution, give the trace theorem's
`substitute` field the `lines`, `order`, `requests`, `domain` and
`output` fields from `Marginal.Agreement`, or prove them separately.
The result preserves accepted tapes and every outcome for the same
driver and initial state, including error states.

**The linked sampled command.** With `--lean-artifact`, a package whose
`output.source` is checked can carry `command_rendered` as well. The
manifest records it in `artifact.command` with the observation
`ordered_sampled_lines`, the sampling theorem it belongs to and the
bound member. The theorem is about the linked `main` as the target's
reader reads it: it writes the sweep's header lines, then one line for
each cell, in order, and ends with exit code zero. The number on a
cell's line is a sum with one summand for each draw, and each summand
equals the source's contribution at that cell for every answer below
the bound. The summands may be added in another order than the source
adds them. Together with `c_N_sampling_i_command` and the trace
theorem, the lines of the linked command on a valid tape are the
sweep's.

On `wasm32` the reader is `HaleWasm.Raster.readCommand` over the
module's bytes. On Linux x86-64 and macOS ARM64 it is
`HaleRaster.Native.read`, which reads `main` in three ways:

- The start of the runtime, the header lines and the teardown run on
  numbers, with the steps of the native command reader. A header text
  and the print format are compared with the image's read-only bytes.
- A cell is read once, from its first instruction, with the registers
  as inputs. A call of the draw routine with the sweep's bound as its
  argument is a new input. A branch on a draw is followed on both
  sides to where they meet. The call that prints the line ends the
  cell, and the word it prints has to split into one summand for each
  draw. Any other call, load or store in a cell is refused.
- The code between cells is read once, as the tests it makes on the
  registers and what it leaves in them, and is evaluated on the
  registers' numbers after each cell. It has to arrive at the cell's
  first instruction once for each cell of the sweep, and then leave
  for the teardown.

A register that holds an address of the image at the first cell is
read as that address, and is checked to hold it at every cell. The
row's `draw` and `cell` are the address of the draw routine and the
offset in `main` of a cell's first instruction. The reader is given
them and holds the code to them, so a wrong value is a refused
reading and not a different theorem. `hale ingest-lean` rebuilds the
reader's application from the row and checks that `command_rendered`
is about it.

The row's `requires` lists what the reading is conditional on. For a
native target: the symbol names and the runtime contracts are
faithful, `main` is entered once on a valid stack with the registers
a call preserves, the draws succeed with answers below the bound, and
`puts` and the signed decimal `printf` write their line and nothing
else. The runtime is quiescent: the words the image lists as guards,
the draining flag among them, read zero, so no loop leaves early.
`open` names what no theorem here covers: the generator's
distribution, the host's implementation of the output calls, and the
runtime routines themselves.

The native reader follows scalar integer instructions and, where the
cells compute in binary64, the floating-point instructions below. A
cell that hands work to another thread is read as a crew (below). A
command that is not read is left out of `artifact.command`, and
`coverage.open_command` gives the reason. The standalone members keep
their own refinements over every word input, which the command theorem
does not replace.

**Cells that compute in binary64.** Where the loop that holds the
cells has binary64 additions, subtractions, multiplications or
divisions, the row's `arithmetic` is `binary64` and `command_rendered`
is `HaleRaster.Float.Corresponds`: the statement the integer theorem
makes, that on every valid tape the source command's events are the
linked command's, which are the sweep's plan and output. Its reader is
`HaleRaster.Native.readFloat`, applied to the same image, data and two
numbers. The audit finds the arithmetic in the linked file again and
holds the row to it.

- The reader keeps the floating-point registers beside the integer
  ones. On ARM64 it reads scalar FADD, FSUB, FMUL, FDIV, FMOV (an
  immediate, a register, and between general and floating-point
  registers), SCVTF, FCVTZS, and FCMP with FCSEL or a conditional
  branch; the two-lane `.2D` forms of the arithmetic and SCVTF, DUP,
  INS, FCMGE, FCMGT, BSL and FADDP; and loads and stores of 8 and 16
  bytes in the frame. On x86-64 it reads the VEX scalar forms VADDSD,
  VSUBSD, VMULSD, VDIVSD, VMOVSD, VMOVDDUP, VCVTSI2SD, VCVTTSD2SI,
  VCMPSD and VBLENDVPD, VUCOMISD with a conditional jump, and VXORPS or
  VXORPD of a register with itself. A constant read at a RIP
  displacement is eight of the image's read-only bytes. Each lane of a
  vector register is followed on its own, as a number, a word, or the
  outcome of a comparison.
- A cell is read once, with its draws as inputs, as an integer cell is.
  The line it prints has to be a whole number made from a binary64
  total: the draws' values added along a tree, each addition rounded,
  scaled and offset with a rounding each, and the fraction dropped.
  Each value added reads one draw. The tree is the code's own, a
  running total or the sums of two lanes such as `(s0 + s1) + (s2 +
  s3)`, and draws that compute the same function of their draw share
  one shade.
- A number stored to the frame is held to the integer reader's rules
  for a slot: inside the frame, clear of the pushed registers, and on
  exactly the bytes of any slot it meets. A slot an integer instruction
  writes afterwards is the integer side's. Where the code runs on
  numbers (the start, the code between cells, the teardown) such a
  number is in the machine's memory as its bits. A zero has bits there
  only where its sign is known, by IEEE 754's rules for the operation
  that made it; one of unknown sign leaves its bytes unknown. After a
  cell, only the slots it wrote are unknown. A cell whose frame address
  could reach a call is not read in binary64.
- The arithmetic is binary64's for finite results: each operation's
  exact result rounded to the nearest value, a tie to the even one,
  subnormal results included (`HaleRound.rndF`). An overflow has no
  value, and neither has a conversion to a word outside the signed
  range, where the machines differ. A cell that would make either has
  no line, and the check fails.
- The check, `HaleRaster.Float.agrees`, runs every cell at every value
  of the draw. Each cell's own bounds are found by evaluation: `B`, the
  largest size of a draw's value, and `η`, the largest distance of a
  value, scaled, from the source's contribution. The print's offset has
  to be a half, no sum or step of the print may overflow, the line has
  to be in the signed range, and the error of the whole print has to be
  below a half: `HaleRound.affineError` over the tree's `drift`, plus
  `n * η`. Then the print is the source's whole sum exactly
  (`HaleRaster.Float.cell_printed`).

The row's `requires` adds one premise to the integer row's: binary64
arithmetic rounds each result to the nearest value, a tie to the even
one, in the default floating-point environment. The theorem is about
the instructions of the linked file. It holds of a file built from
another program that keeps the source's members, as
`tests/lean/verification/rays-shaded.hl` keeps those of `rays.hl`: the
source is verified against that program's file with `--lean-artifact`.
Not read yet: the packed x86-64 forms a build for a host with them
selects, Wasm32 SIMD, and a print whose scale or offset depends on a
draw.

On `wasm32` the same statement is made over
`HaleWasm.RasterFloat.readCommand`, chosen where `main` keeps a binary64
local: the integer reader refuses such a `main` outright. A local of
type f64 holds the 64 bits of its number, as Wasm keeps it, so the
locals at each cell are words, and a cell reads an f64 local as the
binary64 value of its bits. The code between cells may make such a
local from a constant (`f64.const`) or from a word
(`f64.convert_i64_s`, positive zero for zero), both exact. In a cell the
reader follows `f64.const`, `f64.add`, `f64.sub`, `f64.mul`, `f64.div`,
`f64.convert_i64_s`, the four ordered comparisons, `select` on them, a
`br_if` out of a block on them (each local the rest of the block wrote
is the choice between its two values), and `i64.div_s` and `i64.shr_s`
by a constant power of two. The line is the compiler's guarded
conversion: the number kept in a local, its size tested against 2^63,
`i64.trunc_f64_s` in range and the least word out of it. The reading
has no line out of range, which the check rules out, so neither the
trap nor the least word is ever printed by an accepted command. The
audit finds the binary64 locals of `main` in the module again.

**The numerical contract of a cell.** Where a package's visibility
theorem is checked, a native package also carries `HaleRaster.Numeric`:
what a cell that shades in floating point is held to. A linked
binary64 cell (above) is held to the sweep's lines exactly, which is
the stronger statement where it holds; no reader supplies `Errors`
from linked code yet. The contract is stated so that the
readers of each target, and a composition of cells, have one statement
to meet.

- A `Num` is a number as the code computes it: its operations in their
  order, on constants and on signed words converted. Its machine value
  is each operation's exact result rounded to the nearest binary64
  value, a tie to the even neighbour (`HaleRound.rnd`). A rounded value
  is within one part in 2^53 of the exact one (`rnd_close`).
- A `Shade` is what one draw contributes: guards in order, each a
  comparison of two numbers with the number chosen where it hits, and
  the number chosen where none does. At a cell's registers and one
  value of the draw it gives the `Visibility.Reading` a numerical
  implementation owes: for each guard the score, which is the right
  number less the left as the machine has them, and for each
  alternative its value.
- `errorsB` decides `Visibility.Errors` by evaluation at every cell and
  every value of the draw: each score is exact or off by less than the
  gap it stands for, so each comparison comes out as in the exact
  scene, and the chosen value is within `η` of the scene's result.
  `errors_checked` is its soundness.

`Errors` is the premise of the source side's `accurate` and `image`,
which bound the image's error at `δ + η`. The contract covers `η`.
For `δ`, the rounding model bounds a sum whose additions are each
rounded: the machine's sum of `n` numbers of size at most `B` is
within `HaleRound.drift B n` of the exact sum (`total_close`), a
number the kernel computes. Scaling by an exact factor adds a part in
2^53 of the product (`mul_close`), and dropping the fraction moves a
number by less than one (`toInt_close`). Together: the whole number a
cell prints from the machine values of its draws is within
`HaleRound.slack B g n` of their exact sum scaled by `g`
(`printed_close`). That is a statement about the machine values. How
far each of those is from the exact scene is what `Errors` bounds.

The rounding is a model over the rationals. It leaves out a result
that overflows, a result below the normal range, a NaN and the sign of
a zero, and it takes the processor's default floating-point
environment for granted. A proof that uses it has to keep its values
in the normal range, or zero. The linked binary64 reading uses
`HaleRound.rndF` instead, which rounds a result below the normal range
to a multiple of the least subnormal value and gives an overflow no
value, and it follows the sign of a zero where the code makes one.

**Workers that compute in binary64.** On macOS ARM64 and Linux x86-64 a
worker's `run` may compute each message's total in binary64, as
`Int(total * 10.0 + 0.5)` over a `Float` total does. The integer source
is then verified against the linked file of a program that keeps its
members and its crew and only shades its workers in `Float`
(`tests/lean/verification/ray_crew_shaded.hl`). The row's `arithmetic`
and its `code` say `binary64`, and `requires` adds that binary64
arithmetic rounds each result to the nearest value, a tie to the even
one, in the default floating-point environment. The audit finds the
code again in the file, so a package cannot leave the premise out. The
package names its arithmetic without the file as well: in a crew whose
`code` is integer arithmetic, `crew_thread_i` is
`HaleRaster.Crew.WorksInteger`, which also shows that no cell of the
worker computes in binary64. In a binary64 crew it is
`HaleRaster.Crew.Works`, and an audit of the package alone holds each
worker's theorem to the row's arithmetic.

- The worker is read with the floating-point side of the cell reader.
  `run` starts with the caller's numbers in the registers a call keeps,
  which its prologue saves in its frame. A call keeps only those
  registers' low 64 bits, so their upper lanes are not known at `run`'s
  entry, after a call, or at a cell's start, and a two-lane read of one
  is refused until the code writes it. A cell starts with the numbers
  the loop gives it: a constant that is the same at every cell (checked
  at each one), or an input of the cell in a register a call keeps or in
  a slot of the frame, whose number the code between cells computes from
  the words and numbers of the cell before. A cell reads no other number.
  A call, and a quiet call on one side of a test only, leaves only the
  registers a call keeps. On the two sides of a test, a word that
  differs is unknown after them.
- The total of a message is a number with its fraction dropped: the
  cell's sum of its draws' values, scaled and offset. The comparison of
  a cell that computes in binary64 (`HaleRaster.Float.cellFit`) holds at
  the coordinates the cell sends, so the total is the source's integer
  total of the draws' contributions on every answer (`cell_printed`).
  `crew_thread_i` is `HaleRaster.Crew.Works`, the integer crew's
  without its last part, and `crew_collector` and `command_rendered` are
  the integer crew's, so every image the workers can print, in any order,
  is one the reference allows.
- Wasm32 workers in binary64 are not read yet.

**Several workers that shade in floating point.** A crew's package
whose sweep has a checked visibility theorem also carries
`HaleIR.Sampling.Fleet.Crew.Near`, the numerical form of the crew
theorem, on every target. A binary64 worker as above is held to the
reference word for word, because its rounding stays within half a level.
`Crew.Near` is for a print whose rounding does not, and no reader
supplies such a worker from linked code yet.

- `Crew.Near` asks of each job that its word, as a signed integer, is
  within the job's tolerance of the exact contribution of its answers
  plus the job's shift, and at most the job's size. A shift is what a
  job adds once, whatever its answers: the code's offset before it drops
  the fraction, as `Int(t * 10 + 0.5)` adds a half. The sizes of the
  jobs of a cell add up to less than 2^63, so the collector's additions
  are those of the integers (`sum_toInt`) and their order does not
  matter.
- `near`: in every reachable state of the crew, under any order of
  draws, sends and deliveries, nothing is printed yet, or one image is,
  no work is left, every job was taken once, and each cell is within
  the sum of its jobs' tolerances (`Crew.budget`) of the exact total of
  the answers the workers took for it plus the shifts of its jobs
  (`Crew.offset`). `near_image` gives the same over a valid tape of the
  sweep.
- A `Print` is how a job turns its answers' machine values into the
  integer it sends: the function, its scale `g`, its shift `h` and its
  slack. `Print.Close B` says the function is within `slack n` of
  `g` times the exact sum plus `h`, for `n` values of size at most `B`.
  The rounding model's sum, scaled with a rounding and its fraction
  dropped, is one (`Print.rounded`, `rounded_close`), and `Print.plus`
  adds a whole number to another.
- `shaded`: a job that prints with such a `Print` the machine values of
  its answers, each within `η` of the exact value, is within
  `slack n + n·η·|g|` of `g` times the exact contribution plus `h`.
- `rendered_near` puts these together with `Visibility.accurate`. If
  the visibility contract holds at `η` (`Visibility.Errors`) and each
  job prints with `p` the values it allows, then every image the crew
  can print is, cell by cell, within its budget of the reference's
  exact totals at scale `g`, plus `h` once for each of the cell's jobs,
  over the answers the workers took. `nearB` decides the rest of the
  premises by evaluation, and `rendered_shaded` concludes from it.

A cell's budget is a sum over its jobs, because each job rounds its own
sum and drops its own fraction. So a cell split between more workers
may print a different number from one that is not split, and its
budget is larger. Its target moves too: a cell split into `k` jobs has
the shift `k` times. Overflow, values below the normal range, NaNs and
signed zeros are outside the model, as for one cell.

For repeated invocations, `c_N_sampling_i_frames` checks the signed
lines of each frame in the ordered trace. The host state carries across
frame boundaries. A failed request ends the sequence and retains the
last frame's completed prefix, refusal and post-state. The reader
rejects histories with a failure or the wrong frame count. It checks
the header and line count of every frame and verifies that every
data line is a canonical signed decimal before reading a coordinate.
A malformed line invalidates every reading from that history, even
at other coordinates. The proof relates exact
integer addition of these values and rational division by the total
number of draws per coordinate to the normalized estimate. A valid
tape supplies that many in-range values to each coordinate.

When camera inference succeeds, `c_N_sampling_i_recorded` proves
unbiasedness, the exact expected total squared error and convergence
of the expected total absolute error for these decoded readings. It
requires a positive frame count, the product law at each coordinate
and completion for **every** seed in the population. No premise about
the numeric value observed on a successful run is needed. The
`observed` field proves the decoded values satisfy `Marginal.Reads`
for this camera with zero tolerance. Every seed supplies a reading at
the all-zero coordinate and at every other position in the grid. One
witness uses the product tape shared across all coordinates with an
always-accepting driver. This witness does not discharge the random
generator law or the host contract for a concrete runtime. A host
using rounded values still owes the corresponding error bound.
Two implementations with the same checked camera, header and draws
per coordinate preserve entire histories under this driver interface,
including failures. Their declared claims alone are insufficient.

For small finite spaces, discovery also proposes a reduced rational
value for the sum of coordinate variances. With D possible draws and
signed signal values x, each coordinate contributes
`(D × sum(x²) - sum(x)²) / D²`. The calculator evaluates the projected
words using their wrapping semantics and accumulates these moments
with checked integers. `c_N_sampling_i_error` checks the coefficient
again by kernel evaluation of the rational definition. Its conclusion
covers every positive number of frames. The manifest records the
numerator and denominator in `sampling[].output.variance`. The expected
sum of squared errors equals that coefficient divided by the total
draws per coordinate. The number of possible draw values can differ
from the number of draws per frame.

The optional calculation limits the index space to 32 axes and
131,072 units of work. The estimate multiplies the number of
coordinates and possible draws by the sum of the expression sizes,
rank, coordinate count and population size. A data-dependent loop,
excess work or a moment outside the calculator's range leaves a
symbolic error identity with the reason recorded. These limits
apply to the optional variance and visibility checks. Integer overflow,
an unsupported comparison or an absent ordered choice leaves visibility
open with a reason in `sampling[].output.visibility`. The word-level
proof and any independently checked variance remain available.

The application model treats a random call as a request for one
answer on its input tape and a print as a successful line event. The
generator's distribution, host failures, byte encoding, exact
normalization by the consumer and linked execution require their own
evidence. Extraction from checked syntax to the lexical command
remains trusted. When `output.source` is open, the further projection
to the sampled sweep also remains trusted.

The structural fragment accepts one inductive argument. The result is
an `Int` or a value of a declared inductive family. The argument and
result families may differ. Equality compares every constructor and
payload recursively. For a sequence this fixes the order, length and
contents, including any terminal error payload.
A family is a monomorphic record wrapping one nonoptional enum
field. A variant carries signed words or direct subtrees of that family.
At least one variant has no recursive fields. Interpret values as finite
trees. Each function returns a pure expression or matches the first
argument's payload. Every constructor has exactly one explicit unguarded
arm. Field bindings are positional. Constructors supply the payload
explicitly. A call resolves to a single typed declaration and supplies all
arguments. Self calls descend to immediate children of the first input.
Other dependencies form an acyclic graph. Words wrap at 64 bits on
addition, subtraction and multiplication. Bitwise operators have
the same semantics as scalar word operations with literal logical
shift counts from zero through 63. This semantics abstracts from
sharing, allocation limits and the target call stack.

An exact length obligation uses `hale_model::proof::index::Statement`.
Natural binders range over all mathematical naturals. A finite binder
ranges over positions strictly below an earlier natural, including
the empty type at length zero. Hypotheses retain their place among the
binders and do not count as value slots. Reversal is finite reversal
at that length. Only a value projection yields a natural. Neither a
word cast nor a bound on the possible length is implicit.

`hale_types::proof::index::discover` checks the sorts and tries to
contradict the hypotheses together with the negated conclusion.
The supported propositions use equality, natural order, oddness and
negation. Additions and scaling by a natural literal are linear. An
odd number has form `2*k+1` for a natural witness, its complement
`2*k`. Search splits disequalities, combines opposite bounds on a
variable and rounds integer constraints by the common divisor.
This elimination can lose information. An open branch, a coefficient
overflow or exhaustion gives no proof. Discovery allows 256 input nodes
and 4096 row operations. The generated candidate states the original
proposition using Lean natural numbers and finite indices. The kernel
must check it independently. A client using the candidate on another
statement must also establish their correspondence.

The standalone form `require theorem(P)` shares the index statement
and arithmetic search with imported declarations. A typed `forall`
introduces a list of binders. Implications can separate binder groups.
A `Fin<s>` requires an earlier `s: Nat`. Unknown, duplicate or wrongly
indexed variables are type errors. The explicit command-line opt-in
`--lean-derive` requests discovery. Ordinary checks report a deferred
standalone claim as unchecked. It contributes no fact. The topology
keeps an uncertified row even when the command succeeds. A malformed
proposition or an existing failed law still blocks the command.

A natural literal can range through the unsigned 64-bit maximum. The
computed values have unbounded natural semantics. `Odd(n)` abbreviates
`exists(k: Nat, n == 2 * k + 1)` only when `k` is fresh for `n`.
General existential goals retain their bodies. Search tries witnesses
from in-scope natural arguments, finite values, constants and sums.
Replay supplies each witness and proves the instantiated obligation.
A missed witness leaves the row open. Arbitrary existential assumptions
and quantifier alternation require additional reasoning. Source parsing
and correspondence of the generated proposition to the typed statement
remain compiler trust boundaries. No executable behavior follows from a
standalone mathematical theorem alone.

For a guarded position contract, discovery can use this judgment for
a conjunction of signed strict or nonstrict inequalities. Its guard
compares arguments and nonnegative literals. Every used argument must
have a nonnegative lower bound, directly or by transitivity. Each
addition and each multiplication by a nonnegative literal generates a
separate natural bound below 2^63. The final comparisons have their
own proofs. `HaleIR.Position.Fits` relates every mathematical value to
the signed interpretation of the corresponding original word.
An out-of-range intermediate defeats this proof even if the final
comparison would hide the wrap. The guard restricts the statement
alone. Execution has no inserted test. A position bound alone says
nothing about allocation, ownership or the success of an access.

For structural `refines`, the package reifies the typed equations before
simplification. Lean checks their termination, the constructor cases
and any specialization to the original inputs. Discovery can abstract
closed call arguments, then try well-typed arrangements of these values
and the reference result, or an accumulator with an identity element.
The induction hypotheses quantify over the abstracted arguments.
A reference can also be a member. A hypothesis that leaves a reduced
child unchanged stops rewriting there. Every other member still needs
its own proof against that reference.

For a single additive or multiplicative accumulator, the compiler can
retain arbitrary public arguments and generalize the private starting
value separately. The accumulator can appear at any argument position.
Both the evolving public inputs and the accumulator must agree on each
recursive step. The final specialization requires the matching identity
element. `tests/lean/verification/weighted_scan.hl` exercises changing
prices, positions and product factors.

A seeded tail recursion can also refine an independent formula over
right folds of the same data. Both wrappers pass the data and identical
literal seeds. Discovery generalizes the state words to arbitrary
residues below a common positive literal divisor. Each constructor
has at most one recursive child. A simultaneous induction bounds every
summary on the child, proves each next state stays in range and checks
equality of the two resulting observations. When a function combines
several components, each component must agree individually.

With `--lean-derive`, the formula and the terminal cases of the recursion
may use different functions to combine those words. All terminal cases
must use the same function and both functions must have matching word
signatures. The compiler expands the two bodies on one ordered list of
fresh words. The bitwise verifier checks equality for every assignment
to that list. Lean replays this equality on the projected functions
and applies it to the component equalities at each terminal. At a
recursive step the induction hypothesis already gives the formula's
function. Agreement on the seeded example alone cannot justify a
conversion.

The procedure accepts nonnegative constants, masked word fields,
bounded state and summary words, addition, multiplication and signed
remainder. Discovery checks signed upper bounds and compares the two
natural polynomials obtained by ignoring reductions modulo that divisor.
Lean independently proves the bounds, the arithmetic identities and
the equality on each actual constructor equation. In particular each
symbolic addition and multiplication must fit before taking the
remainder. A possible negative dividend or overflow leaves that
derivation unavailable. There is no bound on the length of the data.

In `tests/lean/verification/checksum.hl` the implementation is the
seeded Adler calculation from `deflate/envelope.hl`. The reference
counts suffix length, sums the octets and weights each octet by its
inclusive suffix length, all modulo 65521. For incoming state `a, b`
the components are `a + sum` and `b + a * length + weightedSum`
modulo 65521. Separate laws check the order of the two 16-bit halves
and writer/reader agreement. The writer comparison against
`wrap(encode(xs), weightedTrailer(xs))` proves the same induction
again inside the constructor fields of the actual frame. Congruence
substitutes every occurrence of the identical call while preserving
the other fields. The proof still depends on the shared encoding
and framing functions for the rest of the message.
For an arbitrary supplied trailer the inspection law preserves every
normalized byte and emits exactly one terminal. That terminal is
`End` on equality with the computed word and `Checksum` on mismatch.
The specialized readback then substitutes the weighted result at seeds
1 and 0. This law concerns the checksum check after successful
decompression. Changing the shared step divisor can preserve reader
and writer agreement while losing both independent comparisons.
`points_ledger.hl` uses the same induction with one accumulator,
several constructor shapes, products and modulus 97.

`tests/lean/verification/trailer.hl` composes those equations with
the actual writer and both readers. Its input frame has an arbitrary
payload encoded by the fixed literal writer and an arbitrary 32-bit
trailer supplied as the low bits of a word. The scalar and fused
comparisons separately establish the normalized output prefix, byte
limit and terminal outcome. The checksum comparison happens after
the complete payload. If the limit stops emission sooner, the result
carries `Full` instead. The payload proof covers the fixed writer's
image. Other bitstreams need separate laws. With `--lean-derive` both
comparisons also prove that each output word fits in one byte. Physical
buffer publication still requires the adapter and ownership obligations.

`tests/lean/verification/supplied_runs.hl` checks the same error
precedence on overlapping copies. The scalar reader takes the
bitwise encoding and the single-pass reader takes the direct octet
encoding. For arbitrary supported match batches, both must return
the output of the independently weighted checksum specification on
the expanded payload, clipped to the unsigned room word. Only the
low 32 bits of the supplied trailer are stored. The caller comparison
starts with arbitrary input words before coalescing. All four results
include the full visible prefix and the terminal. No assumption that
the checksum matches enters any of these claims.

`unaligned_receipt.hl` uses the same direct encoder and arbitrary
trailer with a reader that resumes at a bit position inside a byte.
The `stages` comparison keeps the encoded frame and room fixed.
Both readers are compared with the scalar decoder on arbitrary frames.
The `receipt` comparison checks the entire result against the original
input and supplied trailer, including when output capacity runs out
before the checksum is checked. These are source comparisons. A
physical output buffer still needs the target adapter and ownership
checks.

The capacity in `bounded_writer.hl` counts encoded octets. The worker
starts with arbitrary symbols, pending bits, word, trailer and room.
It compares the complete result with limiting the packed bytes and
trailer. On a two-octet emission it consumes one slot and checks
the remaining room before the second octet. At the end it limits the
final octets and trailer together. The outer comparisons include both
header octets, the checksum over the expanded input and the coalescer.
They cover the same supported batches as `packed_matches.hl`. Each
result is a sequence of bytes with an `End` or `Full` terminal. The
capacity is the unsigned interpretation of the room word. Physical
allocation, publication and ownership require separate evidence.

In `bounded_transfer.hl` the input to the decoder is a complete
frame. The caller discards incomplete encodings, including a valid
prefix with a missing trailer byte. Its specification tests the length
of the independent encoding against the first capacity and returns
`Full` with no bytes on failure. On success it returns the original
low octets limited by the second capacity, preserving the terminal.
The comparison covers arbitrary finite inputs and both unsigned
word capacities. The encoder and caller have different observations.
The separate writer claim retains every partial encoded byte.

In `bounded_codec.hl`, the same publication rule feeds a decoder
that reads the first block from octets and continues at the remaining
bit position. Its comparison with the scalar decoder quantifies
over every input frame and output capacity. The caller equation
then covers both the complete frame and the failed publication. An
empty published frame is truncated input, whereas an unsuccessful
publication returns `Full`. The proof distinguishes these outcomes
and preserves the decoded bytes preceding a failure.

For this result, `--lean-derive` can infer a capacity through a
conditional with a terminal on one arm and a bounded call on the
other. It checks the terminal has no recursive tail and follows the
callee's budget back to an unchanged public word. Replay splits on
the actual test. Zero length discharges the terminal arm, and the
other arm applies the callee's bound at the exact arguments. A
changed budget expression or a nonterminal exit rules out this
inference without invalidating an independent equality.

A match can return a bounded call in one arm and terminal
constructors in all others. The compiler follows whole results
through forwarding functions to that match. It traces the consumer's
budget back through the match parameters and the wrappers to a
single public word. A constructor field, a computed expression, or
a second arm returning data blocks this inference. Replay proves a
bound for every scrutinee before applying it to the caller's actual
arguments. On the active arm it also checks any prefix operations
between the limiting traversal and the returned value. The empty
arms require no assumption about the input that reaches the match.

In `bounded_trailer.hl` the sender can supply any trailer word.
The writer emits its low 32 bits. A partial frame still yields
`Full` without decoded bytes. On a complete frame the specification
computes the checksum independently over the original low octets.
If the output capacity runs out first, the caller returns the decoded
prefix followed by `Full`. Otherwise it returns all the octets followed
by `End` or `Checksum` according to the trailer. The comparison covers
every finite input, both capacity words and every trailer, including
words differing only above bit 31. These observations concern the
source model. Physical buffer safety and linked execution require
separate evidence.

In `receive_external.hl`, the sender can supply any finite sequence
of words, including malformed or truncated frames. Both readers must
wait until the entire input fits. Otherwise they return `Full` with
no decoded bytes, even for an invalid first octet. On a successful
publication, the observed bytes and terminal result must equal
`frameSpec` on the original input at the independent output capacity.
A published empty frame is therefore distinguishable from a failed
publication. Input fit counts cells and each cell supplies its low
eight bits. Output length and byte range have separate proofs.

For callers that pass a conditional producer to a match,
`--lean-derive` can reprove a declared producer comparison at the
actual arguments. The caller may also use a proved comparison of
the consumers. Discovery substitutes the producer inputs into the
test and requires the same comparison and operands in the reference.
Replay distributes the consumer over that conditional with Lean's
`apply_ite`, holding every other argument fixed. Each result must
agree by conversion or by independently proved equations. Discovery
first tries one or two comparisons at the reference call's arguments.
If a declared implementation forwards to another call, discovery can
instantiate that body once. It compares the consumer result with the
inner call, either directly or through a common result. Both inner
equations use the exact substituted arguments. Only the last equation
uses the outer arguments. Replay checks each equality, including any
use of symmetry, inside the original conditional. Neither branch can
assume a verdict for a declared claim. The search shares the existing
selection, expansion, normalization and replay limits. Unsupported
shapes leave the dependent comparison open.

In `published_groups.hl`, publication depends on the encoded length
of the chosen implementation. Both the fixed and dynamic writers
include the supplied trailer. If the frame fits, the observable
result consists of the decoded bytes and status at the original
reader quota. If it does not fit, the result is `Full` with no
bytes. This compares each path to its own fit test. It establishes
no equality of frame lengths or guarantee about physical storage.

A recursive word observation can also expose the effect of a builder
on an arbitrary existing sequence. For a comparison of
`observe(build(xs, args))` with `observe(xs) + cost(args)`, discovery
tracks the original input through each helper. The accumulator can be
in any helper argument position. Each added constructor must use an
observer arm of the form `observe(child) + weight(fields)` or the
reverse sum. A helper may choose between two sequences by a word
comparison. Discovery follows both arms. The observer can also take
word parameters such as the price to count. Each recursive call must
preserve those parameters. A helper may use an expression of its own
arguments only when substituting the actual arguments recovers the
same query. Its increment must use the same query before and after
the transformation. A conditional weight may reduce when the tested
value equals the query. Replay proves the increment of each helper on
arbitrary inputs from the actual equations and earlier increments,
then checks the final word equality. This covers counts and weighted
totals in `tests/lean/verification/additive_events.hl`. The result
uses wrapping 64-bit addition. Equality of these observations alone
does not equate the produced sequences or bound physical storage.
The search uses at most 64 nested expansion steps, a work budget of
32768 and increments of at most 1024 expression nodes per helper.
Failure to find such an increment leaves the ordinary comparison
strategies available.

A recursive reader can also check the exact prefix produced by the
builder. Its second argument counts the remaining constructors. A
nonzero count on an inserted constructor must reduce to a call on its
immediate tail with the count decremented by one and every remaining
parameter unchanged. Payload comparisons must follow from the actual
constructor fields. With a zero count, the reader must return the
reference value on every possible original constructor. Within a match
arm the original argument denotes the constructor rebuilt from its typed
field slots. Only a recursive field slot can justify descent.

For every helper the compiler derives a count and a natural upper
bound. The transfer equation holds at every residual count whose sum
with this bound fits an unsigned 64-bit word. Sequential steps add
their bounds and choices use their maximum. An overflowing sum cannot
be a certificate. Replay checks the guard on each unit step, the
intermediate count on each substitution and the final comparison
between the derived count and the original request. Independent masked
conditions can share the requested projection when bit routing justifies
every replacement. For a sparse mask the interval can contain values
outside the image of the mask. The finite comparison applies the mask again
on the reference side and replay proves that this preserves the original
value. A failed search leaves other structural comparisons available.
The observation of the declared claim is the ordinary reader's result.
A reader can reject mismatches and return the entire remaining suffix.

During structural induction the same finite table may occur at
several call sites. A package can reuse the closed kernel decision
only for the same mask and the same ordered pair of expressions
after substitution. Each application still supplies its own arity
and operand, recovers the original terms and proves its branch
result. A different table requires a separate kernel decision.

For these countdowns the compiler also tries to infer one repeated
constructor from the builder itself. In a separate budget of 32768
units it substitutes each helper's actual arguments and compares the
complete constructor, including the tag, tail position and fields
that the reader may ignore. A uniform prefix gets a theorem
`HaleIR.EquationsN.ordered_I` relating the actual builder to
`Nat.repeat` of that constructor on the original suffix. Its natural
count is the unsigned value of the requested word, with all additions
checked for overflow. The theorem does not rely on reader behavior.
For the same builder at function index J, `run_J` proves execution of
the typed request `rJ` on `source` with result `fJ` at those arguments.
`Runs.projects` gives existence and uniqueness. Rewriting that result
by `ordered_I` identifies the execution result with the repeated
constructor sequence. These are model equations. Source extraction
and the linked implementation still need their own justification.
The claim proof uses this equation and proves that the actual reader
consumes one such constructor at every nonzero count. If a uniform
constructor cannot be inferred, the reader-specific proof remains
available. Neither this auxiliary equation nor agreement of a reader
with its specification proves that a parser chose a legal command.

When wrappers unfold to a producer followed by a consumer, the
induction hypothesis may relate the composed functions directly.
After applying it to recursive children, the checker compares
constructors positionally. A residual bit equality uses the same
checked observation as a scalar claim. Each distinct word slot has
its own input. At most 32 distinct bit comparisons per lemma are
attempted. A mismatch in a constructor, field or tail needs its own
resolution. Checking a prefix cannot establish the whole result.
For a pair of recursive calls with equal initial word arguments, discovery
can generalize the two copies of each such argument to one arbitrary word.
The induction must reestablish that relation on the arguments actually
passed to each child. For a test of equality or disequality the two
programs can use opposite branches. The proof must justify agreement
of their tests after accounting for polarity, then prove both outcomes.
Even when both tests are false, both selected results remain observable.

When direct induction cannot compare a producer followed by a consumer
against a unary reference, the compiler may split a recursive case
at a common nested expression. Each arm may have one recursive child.
Both producers must return typed data. The two stages quantify over an
arbitrary intermediate suffix and result, with a premise that consuming
that suffix at **all** parameter values gives that result. The inner
stage uses the induction hypothesis on the strict child. The outer
stage uses the inner stage instantiated at the actual arguments. A
terminal arm has no such premise. Every step uses the existing equation
reducer, bit certificates and branch checks. Replay can share an
identical step only when its field types and both sides agree.

The search follows the first recursive path on each side, taking up
to eight nested calls or constructors as candidates and choosing the
innermost proper expression shared by the recursive alternatives.
It attempts one split per recursive arm. Each reduction retains the
96-level limit. Two ordinary induction budgets (262144 work units
total) cover all arms and both steps. The proof has no input length
bound. If either step is unresolved, the split provides no conclusion.

A composition can carry shared state at different argument positions.
Discovery proposes a common tuple for two equal, nonoverlapping runs
of closed arguments. Other arguments keep their initial values. Lean
checks the specialization and requires every recursive step to produce
the same new tuple on both sides. Matching initial values alone cannot
discharge this obligation.

For a constructor result, `--lean-derive` can also match the entire
nonempty tuple of closed arguments on the reference side to a
contiguous run in a longer implementation tuple. The sorts and initial
values must agree in order. The induction quantifies the matched state
and every public input. Other closed arguments keep their values at
the point where the two computations are compared. A candidate has to
prove the full result for each constructor and specialize to the original
entry. This uses the existing equation reduction budget and proof format.

There are at most 16 closed arguments in this search. The separate
enumeration of linear contexts uses at most four. A signed remainder
requires a positive literal divisor and uses `BitVec.srem`. An equality guard can be proved false by exhibiting one
bit whose two symbolic circuits are complements for all inputs. Lean
checks the bit position and both expressions. Syntactically different
circuits alone do not imply a disequality.

Structural comparisons quantify all inputs in a common product. A consumer applied to a conditional producer inspects only
the selected value. In Lean each distribution step follows from a
case split on the original test. For a specification returning a
linear recursive type, discovery looks for a limiting traversal whose
second argument is a public word input. Each constructor with a recursive field counts as one
element. Each terminal constructor contributes zero. Families with
multiple recursive fields are outside this observation.

The bound may come from the reference or its final traversal.
With `--lean-derive`, discovery also considers traversals carrying
additional arguments, including histories and word registers. It may
use a member's traversal when the reference has no direct bound.
Discovery follows every branch. Emitting one element requires a
nonzero count and a recursive call on a child with the count decreased
by one. A traversal without emission may pass the same count. Lean
generalizes all carried arguments in the induction. When a member
supplies the bound, replay first rewrites the reference to that
member using the checked result equality on the entire input tuple.
The reference bound transfers to every member by the same rule.
The bound quantifies over all finite inputs and interprets the selected
word as an unsigned number of slots. Its entry in `sequence_bounds`
identifies the zero-based argument, unit and interpretation. The root
is `c_N_capacity` for argument 1 and `c_N_capacity_argK` for a later
argument K. The importer checks each conjunct against the imported
entry and the declared argument of its function type. It uses the
same argument for the capacity, buffer and byte range theorems.
Renaming the roots and changing the manifest together cannot substitute
a different word. For instance, in `history.hl` the copy distance can
be one when the room and actual output length are both three.
Removing either optional byte report leaves the capacity check active.
An unbounded reference may still admit a refinement proof without
this additional theorem.

With derived search, the limiting traversal can return a constructor
through a nonrecursive helper whose fields are parameters. Discovery
substitutes each actual argument at its declared field position. The
capacity induction unfolds exactly those definitions. Public bounds
and the internal length bounds for indexed reads use the same check.
A helper constructing two cells cannot justify a one-slot charge.

For a recursive worker initialized with empty history, a bound on
the emitted result and a bound on retained history are independent.
When all updates use a single zero-reset prepend, the compiler can
also check the length of the history at every reachable worker call.
It checks the guard on the current count and, for each emission by
the trimming traversal, a second guard on the decremented count.
Induction under a nonzero limit shows the trimmed length plus one
fits the original unsigned limit. Thus prepending a head fits, and
the zero branch resets to empty.
The call invariant in `c_N_projection` measures the actual carried
history against the original control argument. A missing spare slot or
a nonzero reset marker leaves only this extra bound unavailable. This
count concerns logical cells. It places no bound on cumulative arena
allocation, copy cost, stack use or the range of the retained words.

A bounded result with a single recursive constructor carrying one word
and one tail also admits a lossless byte-buffer view. The payload and
tail can appear in either order. Reading back the written bytes with
the returned count and complete terminal must recover the reference,
including a late error and any terminal metadata. The `_buffer` root
on the capacity theorem couples each projected implementation and
the reference to this view. `sequence_bounds[].byte_output` retains
two conditions. `Fits` requires the destination span, address and
unsigned room to fit the address width, and the full room to fit at
the stated offset. `Exact` requires each payload word's unsigned value
to be below 256. An invalid request yields no memory update. A valid
publication preserves all bytes outside the emitted prefix. A disjoint
update commutes with publication.

With `--lean-derive`, the compiler also attempts to prove `Exact` by
structural induction over the projected reference equations. It accepts
literals from 0 through 255 and a bitwise AND with such a literal on
either side. A terminal contributes no payload words. Both branches
of a choice must preserve the bound. A helper can require that its
first input already satisfies `Exact`, then reuse its head, tail or
whole stream. A call to such a helper must prove that premise at the
actual argument. Recursive calls use the existing structural decrease,
generalizing the remaining arguments. Only a reference whose bound
has no outstanding input premise receives a `_bytes` root. Result
equality transfers that bound to each implementation.

A projected scalar helper may produce a byte on every path or a byte
or one fixed out-of-range literal. Its proof covers every input,
including every recursive lookup. The latter summary can supply a byte
only where a branch excludes that literal for the same resolved call
and all its operands. Either operand order is allowed. Nested branches
retain those facts within their own scope. A second unhandled marker,
a wider mask or a check at a different index leaves the bound open.
The proof observes the original word before any narrowing.

If this direct proof leaves the bound open, the compiler can infer
predicates on intermediate constructor families. Each predicate
requires the same property on every recursive child and bounds only
the additional fields demanded by consumers. Different variants can
carry different obligations, including an embedded family or an
unrestricted terminal code. A helper may require several arguments
at arbitrary positions. The search propagates those requirements
back to the actual arguments, including changed recursive arguments,
and repeats until the selected fields and input positions stabilize.
The limit is 64 passes and 131072 expression visits in total. An
unsupported expression or exhausted search leaves the dependent
range proof open.

A payload can subtract a constant from a masked word, possibly after
a logical right shift. A signed lower check on the same masked operand
must hold on the branch that emits the payload. The mask and threshold
must fit the nonnegative signed range. Lean checks that the shifted
threshold covers the subtrahend and that subtracting it from the
shifted mask leaves less than 256. This proves byte fit without assuming
that wrapping subtraction preserves order. For example, the unaligned
readers use different thresholds for short and full fixed codes.

The generated `selected_K` definitions state the inferred predicates
over the same inductive types as the source equations. In the presence
of remaining input premises, `HaleIR.EquationsN.conditionalReady`
states those implications for every member and the reference. This
is a conditional theorem in the generated package. Closing all premises
at the public reference permits the usual unconditional `_bytes` root.

When the full set of remaining premises can be represented as byte
predicates, `sequence_bounds[].conditional_word_fit` identifies that
existing theorem, its adapter and the ordered `requires` list. Each
`argument` is the zero-based position in the public signature.
`byte` requires the word's unsigned value to be below 256.
`exact_words` requires that bound for every word in the lossless
output view of the argument. `selected_K` applies the named predicate
in the claim's equation namespace to that argument. Its constructor
equations specify exactly which fields are constrained and how the
predicate recurses. The index K is local to that projection.

Ingestion reconstructs every implication against the compiled reference
signature. It checks the complete argument and premise vectors on each
member and the reference, as well as the original adapter and producer
dependencies. The entry is mutually exclusive with `word_fit`. A premise
outside these forms leaves the implication in the Lean package without
a conditional inventory entry. No model or linked claim is added.
A caller using `Ready.write` must still establish the listed predicates
and a fitting destination.

When a complete Wasm32 recursive binding also carries the capacity,
`artifact.byte_transfers` can identify a `c_N_fF_publish` theorem for
that member. Ingestion checks the member execution and the publication
against the same reference call. Publication requires `Fits 32` for
the caller's span, offset and unsigned budget. With `word_fit`, the
compiler discharges the byte requirement on every input. Otherwise
the caller must also prove all `conditional_word_fit` predicates.
Under those premises `Written` recovers the result
from the emitted bytes and the full terminal, including a failure after
a valid prefix. It preserves every address outside the written prefix.
This contract applies to the caller's memory adapter. The backend still
owes input mapping, writable ownership, disjointness from live inputs
and agreement of actual stores, count and terminal. Supplemental roots
do not contribute another linked claim.

A transfer can include `source_calls` for enclosing projected routines.
Each path lists function indices from the outermost routine to the
direct caller. A `c_N_fF_via_C` root quantifies over all inputs of C.
`Makes` proves that evaluating C reaches F with the indicated values.
The publication theorem applies to those values, retaining its original
premises. `Runs` supplies C's result with the reader's reference result
substituted at that occurrence. Ingestion reconstructs the arguments
and the surrounding expression from the imported definitions.

Discovery follows straight-line applications with one direct reader
use, a computed first argument and a forwarded room argument. An outer
wrapper must call the next routine in tail position. The search considers
up to 16 levels and 16 uses per binding. Branch-dependent calls receive
no such unconditional assertion. These observations have `scope: source`.
The outer routine, its input producer and postprocessing still require
their own target proofs.

A source call may have a `prepared` entry for a producer P passed as
the reader's first argument. This requires a single byte premise on
that argument. The compiler starts with the reader's field demands,
infers any additional fields needed in P, and proves the required
predicate over P's output for all its inputs. For selected fields,
structural induction projects the stronger invariant to the reader's
predicate. This projection currently supports word and recursive fields.
For the output family, the predicate is exact byte fit of the word list.

The `c_N_fF_via_C_prepared` theorem applies this proof to the actual
arguments at the call. It preserves the destination and room condition.
Ingestion checks P's identity, the universal producer theorem and the
specialized conclusion against the original publication. An unknown
producer, a remaining producer premise or an unsupported projection
leaves the original conditional publication intact. This is still
publication of F's result before C's postprocessing.

An optional `prepared.delivery` root extends the observation to C's
own result. It proves that C returns a prefix of the reader's word list
and publishes C's count, terminal and payload under the same destination
condition. A header error can drop all bytes. A checksum failure can
return a different terminal after an unchanged prefix. Publication uses
the original memory and requires no intermediate write.

The compiler checks every arm along the path from the reader result
through enclosing calls. A step can return its input, choose a terminal,
or emit the unchanged head and recurse on that input's tail with new
registers. The proof checks both arms of a conditional. Substitution of a
different payload leaves this prefix obligation open, preserving any
proofs of the inner publication and execution. Ingestion checks the
prefix and final publication against the enclosing call and the
reader's actual arguments. These roots remain source evidence.

When the immediate consumer also survives linking, `prepared.stage`
adds a theorem about both workers at this source use. For all caller
inputs, evaluation reaches the consumer request with the reader's
result in its first argument and the original register values in order.
The Wasm executions share that result under the assumption that it
stays live and immutable. For every replacement of the consumer result,
the surrounding source calls deliver a prefix of the replacement's
words. The theorem also identifies the caller result with those calls
applied to the actual consumer result and proves the corresponding
prefix and final publication.

Ingestion reconstructs the path and checks the theorem type. A
conditional occurrence, repeated reader or discarded result cannot
supply the required path and delivery evidence. The enclosing caller
remains a source observation. The worker proofs do not establish a
linked invocation by that caller or a physical destination write.

A separate enclosing refinement can use the same retained workers.
Each `prepared.frames` row names that claim by ordinal and records
`scope: "linked_stages"`. The compiler proves that the workers commute
with the change of inductive types between the two projections. The
proof starts with the caller's own input and room, including any
required initialization. It applies the stream and optional inspection
to the exact operands at the strict source call. In the caller's
projection the delivered result equals the reference result, including
any prefix retained on failure. Publication uses that result's count,
bytes and terminal, subject to the original destination and room fit.

For a producer that passes the same expansion to two argument slots,
the `writer` identifies the retained expansion and its source consumer.
The Wasm proof follows the recursive suffix, ordered pushes and copies
on arbitrary input. The source proof reaches the consumer after
evaluating both arguments. Ingestion checks the argument positions
before specialization, both image maps, the caller and reference
identities and the exact final observation.

When the linked caller retains the path to this consumer, the optional
`parser_call` list records the ordered preparation functions and their
literal words. An empty list denotes the original input. The caller,
expansion and parser are identified by the frame's existing indices.
The compiler resolves their private symbols and pointer and word
signatures in the same module. It checks the call sequence against the
caller trace, allowing scratch creation paired with setting the caller
arena. For all entry registers and replies, the trace reaches the parser
with the first and second expansion results in order. Both expansions
take the same prepared pointer. Ingestion reconstructs the application
chain from the caller's own projection, down to the input and constants.

The `parser_call` observation ends at the request. If the caller was
specialized away, the record has no `parser_call` field.

An optional `continuation` checks the remaining linked caller on an
arbitrary typed parser reply. It follows that reply into the result
copier, including the distinct copier for a nested expansion, and
checks the copied pointer, original room and fresh empty history at
the stream call. Header tags select literal or projected word arguments
for the stream and optional inspection. Delivery uses the same header
and the latest result. The caller must return the last copy after
releasing its scratch arenas. The proof assumes the validated private
ABI, live immutable input, successful fresh allocation, noninterfering
arena operations and sufficient stack and memory.

The conditional frame theorem composes that continuation with the
paired expansion. It accepts the direct input or a checked preparation
return and field selection. Its `parser_correspondence` premise requires
the named parser on the two ordered expansion images to return the
source consumer's complete image. Under that premise the linked result
is the reference image at the caller's input and room, including the
exact terminal and any prefix retained on failure. Ingestion checks
the linked site, copy and stage dependencies and reconstructs the
premise and result from the source application.

When a matching `parser_results` worker is available, the nested
`continuation.execution` theorem instantiates that premise with the
checked worker on both actual expansions. It identifies the parser
entry including its copier and layouts. An unrestricted worker closes
the parser obligation. A restricted worker leaves its exact domain as
a premise of the enclosing theorem. Both inputs are expansions of the
same data, so `empty_first_or_short_second` requires an expansion of
at most one cell here.

For each guarded worker prefix with an arbitrary tail, the optional
`continuation.execution.prefixes` list pairs a caller theorem with its
worker theorem. The actual expansion supplies the first worker input
and must equal the entire second input, including the tail. Ingestion
reconstructs the word, tail, guard and fold premises from the checked
worker type. For the retained headers, payloads `07` and `03 00` reach
the reserved block type and the final fixed end symbol respectively.
The closed two-cell worker case cannot occur on whole octets. Other
parser paths, external input mapping and physical stores remain open.

For a right fold that retains a suffix and then prepends each earlier
word unchanged, `continuation.execution.source_bytes` can name additional
conditional theorems. The compiler derives the suffix length from the
first state carrying the empty payload. It checks the base and the
inductive step against the projected equations. The parameters to
`finish` are the trailer words in input order followed by the payload.
The payload may have any finite tail.

A `_bytes` theorem gives both the exact expansion and the same caller
result at arbitrary room. It requires the projected header comparisons
and masks on input words. Each bit is taken in the writer's actual
order. Zero input fields suffice for a zero-initialized fold tested
against zero. The theorem replays the original wrapping fold and keeps
the unused fields of the final word before the expansion of the tail.
A `_excluded` theorem instead proves that a closed tape shorter than
one expansion and longer than zero is unreachable for every payload.

A `_literals` theorem discharges the final reader's `Accepts` premise
from the source words. The compiler follows binary input edges up to
the first emitted row. It retains a code only when that row returns
the recursive result on the exact remaining child with the initial
registers restored. Discovery is bounded to 16 bits per symbol and
16 consecutive code ranges under the structural reduction budget.
The sequence of symbols has no length bound.

For the retained fixed-block readers, the recovered alphabet has 256
values. Symbols 0 through 143 use eight bits of the symbol plus 48.
Symbols 144 through 255 use nine bits of the symbol plus 256. Each
code is read high bit first, while the projected writer exposes each
octet low bit first. The theorem requires the existing header gates
and a payload whose fields equal the three bits `1,1,0`, the codes,
seven zero bits and the supplied padding, in order. For example,
`63 e8 9f f0 1f f0` encodes 0, 143, 144 and 255 with four final
one bits. The trailer words remain independent.

Lean checks each symbol on an arbitrary unread suffix against both
the reader transition and the source output equation. Induction on
the list then proves the exact literal rows and retains the reader's
own result on the end marker and padding. Excess input can still
produce a failure. The source theorem supplies the exact expansion
and reader premise, leaving execution to the separate caller proof.

A `_tokens` theorem supplies the block predicate for an ordered list
of nonfinal fixed blocks, one final fixed block and the **exact**
remaining fields. Each block can contain any finite mixture of literals
and length/distance pairs. The source proof reads the actual code ranges,
bases and extra-bit widths from the projection. Both code indices and
each extra field are bounded by the recovered table. Extra bits are
read low bit first. The proof preserves the returned plan, including
the copy distance and count, without presuming a valid history.

A matching `_stream` entry in `artifact.frame_readers` applies that
source proof to the linked `_blocks` caller. For every output capacity
the result is the reference image on the same framed input. The
premises are the selected header guards and equality of the complete
payload expansion to the packed fields. For example, payload
`72 04 02 c0 fe 03 00` describes a literal 65 and a length-three
copy at distance one, then a second block containing literal 255.
The second header starts inside an octet. Skipping the intervening
bits, changing the distance or dropping padding changes the premise.
No checksum, available history, or successful delivery is assumed.
Failures retain the reference result.

Ingestion checks the source array against the ordered worker paths,
reconstructs excluded tapes and checks the expansion, raw argument,
room and reference result of each lifted caller. The exact byte
conditions are premises in the theorem type. These optional roots
leave the worker domain, open obligations and binding inventory unchanged.

Ingestion requires the execution theorem and all applicable guarded
prefixes when the continuation and matching worker are both present.
Regenerate older packages that contain both stages before auditing them.

When the outer delivery worker survives linking, `delivery_worker`
names its checked body. The worker takes the parent arena, a header
image and the reader or inspection result. Every input tag either
selects a fresh nullary terminal or retains the entire supplied result.
The copy into the parent must use that selection. In particular a
retained prefix on failure passes through the same deep copy as a
successful result. Ingestion checks the header image, the two operands
in the caller and the output copier from the same linked module.

The `open` list tracks outstanding obligations. A checked continuation
removes `outer_caller`. Parser correspondence remains open without
separate evidence. Delivery stays open when its worker is unavailable.
Mapping external input to a well-formed image and writing physical
output bytes require separate proofs. A frame cannot fill a claim
binding.

In `plan_ranges.hl`, `expand` requires byte-valued `Literal` fields and
passes unrestricted `Copy` distances to the window and lookup checks.
An arbitrary public plan may contain a literal of 511. The producer
`prepare` masks each literal and passes the remainder through the
copy builders, so the composed comparison earns `c_2_capacity_bytes`.
This covers prepared plans through expansion and limiting. Deriving
the same property for an arbitrary wire parser requires evidence for
its actual producer equations.

For selected arithmetic payloads, a second analysis discovers an
inductive table of intervals indexed by a word counter. Common equality
and disequality tests on ordinary arguments guard the table. Literal
resets provide row zero. Each continuing edge increments the counter
or sets the next value directly. A row must establish every possible
successor or contradict an actual branch guard. At a call from outside
the recursion the proof must establish a reset or show that the phase
is inactive. No invariant on internal function parameters is assumed
at the public boundary.

The compiler checks bounds on the actual 64-bit additions, products
and subtractions before using mathematical intervals. A failed signed
less-than test against a nonnegative literal can raise a lower bound on
the same resolved expression. One-bit fields require an explicit input
predicate or a producer proof. For a logical right shift by `k` of a
masked word, the unsigned result is at most the unsigned mask divided
by `2^k`. Either operand can supply the constant mask. Lean checks this
upper bound is below two. Shifting any word right by 63 also suffices
by the width of the input. Retaining a second bit can invalidate this
step even when two consumers agree on the entire result.

Generalization is over the entire input, including malformed suffixes. The
analysis attempts up to eight counters and tracks up to eight word
parameters, 512 relevant call or emission sites and 32 rows per
function. Each generated arithmetic induction has a local limit of two
million Lean heartbeats. Unsupported or unbounded arithmetic leaves
the independent byte adapter and length theorem intact.

For `fixed_block.hl`, the reference parses the actual bit stream.
In the literal phase the compiler derives prefix intervals of 24 to
127 at seven bits and 200 to 255 at eight bits. These justify both
subtractions on the respective literal paths. The resulting
`c_0_capacity_bytes` covers arbitrary input words and room, including
invalid and truncated inputs. The independent writer round trip retains
`c_5_capacity_bytes`. In `stored_ranges.hl`, the same analysis infers
a payload accumulator between 0 and 127 and weight 128 at the last
bit. Length validation, skip count, malformed input and terminal
statuses remain in the ordinary program. These bounds establish the
byte condition on the projected readers.

The independent `complement` claim uses the same stored block reader.
It supplies the low 31 bits of an arbitrary word as the partial
accumulator and bit 31 as the last input, followed by an arbitrary
tape. The reference compares the high half of the low 32 bits to the
16-bit complement of the low half. An invalid pair yields `Length`.
A valid zero length yields `Boundary` with the exact unread suffix.
A positive length starts the payload reader with the decoded count.
Equality covers the whole returned plan. Both sides use the same
payload reader. This claim starts at the last field transition and
does not establish how earlier bits reached the accumulator.

The separate `complete` claim starts at an octet boundary, before any
length bits have been read. It compares `parseStored(xs, 0)` with a
reader of two little-endian 16-bit fields. Sequence induction checks
each earlier end, then four arbitrary words and an arbitrary suffix.
The reference independently masks every octet. Equality covers
truncation, complement failure, the empty boundary, every literal,
premature end and the exact remaining tape. A nonempty length passes
the low 16 bits to a separate byte reader.

The `bytes` equation compares a bitwise machine at an octet boundary
with `counted` on arbitrary octets and an arbitrary count word. At
zero the machine is in the length phase. The reference consumes one
length byte at once, then shares the remaining length continuation.
At a positive decoded length, the reference consumes whole bytes and
stops at one, preserving the unread suffix. This path cannot enter
the zero arm recursively. `complete` compares the original machine
with a four-byte length specification that calls `counted` only on
nonzero lengths. The proof uses `bytes` at the actual suffix and
length. It does not assume the program satisfies the helper claim.

For a repeated comparison with a literal, opt-in discovery can split
an induction case before unfolding the recursive calls. It tries up
to eight equalities between a public word parameter and a literal
exposed by the equations. Constant word operations, including negated
literals, use the usual wrapping reduction. Either operand order can
match. A result applies only to that exact test in that case. Both decisions must close. The induction hypothesis
quantifies over the parameter again, including changed arguments on
the tail. Replay performs the split after generalization. Reusing a
helper for a grouped prefix requires a separate induction, the full
argument substitution and the existing prefix checks, including all
short endings. No evidence may depend on the prefix goal itself.
The same rule supports packed sums in constructor fields.

In the same example, the domain of the `padding` and `dispatched`
claims is an aligned, nonfinal stored block. The low three bits of
the first octet are zero. All five padding bits and the entire
remaining input are arbitrary. `tagFields` checks the bit layout and
`boundaryAtEnd` checks that the suffix of complete octets has length
zero modulo eight. The dispatcher `one` calls `storedBlock` with the
offset computed from the actual unread tape. The `padding` proof
compares that call with entering the reader at the next octet.
`dispatched` composes this result with `complete` to compare `one`
with the four-byte specification, preserving the full plan. No
alignment fact for a block following a compressed block, final-block
handling or physical input bound follows from this domain.

The separate `flagRead` group quantifies over complete stored headers
at all eight bit positions. Each entry supplies the low bit of a word
as BFINAL, two zero block-type bits, zero to seven arbitrary padding
bits and any suffix of octets. The reference consumes the length pair
and payload in bytes. It preserves the unread tail on a nonfinal
boundary. On a final block it keeps all literal and copy actions and
earlier errors and checks the remaining padding at a successful
boundary. The `finalTail` claim checks the common padding scan on
complete octets, including the empty suffix. A prior compressed
block's choice of cursor and incomplete headers remain outside
this group.

`flagAlign` compares the actual dispatch with a call at the length
field. In the first reuse round, `endPolicy` carries the checked
byte comparison under the original final-flag function. The separate
`flagPolicy` and `interpreted` comparisons check flag selection with
a recursive reference for terminal actions. `alignedMeaning` composes
the results in round two. The last round uses `flagAlign` for each
member of `starts`. Every required equality must replay in the
consumer's own context.

After the earlier opt-in composition attempts fail, search can pause
at a known constructor to reuse a proved equation under a word
operation. It matches the resolved expression, including both operands,
and rebuilds the original application or word context. This retry
allows up to 32 intermediate reductions within the existing budget
of 131072 units, eight uses and sixteen candidate trials. The proof
must reestablish each auxiliary equation, every intermediate equality
and both public endpoints. A definitionally equal step may close by
reflexivity. Other conversions must follow from the emitted equations
and checked word identities. No claim verdict enters as a hypothesis.

A call to a conditional consumer may remain an application of the
resolved function when a wrapper would otherwise expose an open
test. The worklist retains all arguments. A congruence step under
that call proves equality of the substituted argument and retains
the other arguments exactly. The retry can expose one constructor
inside such an argument before expanding the entire consumer.
A rule whose head function is absent cannot match. Grouped prefix
search considers direct calls of the required function before
unfolding candidate wrappers, retaining model order within each
class. These choices give no evidence for either outcome of a test.

The opt-in search reuses the existing prefix limit and separate
conditional comparisons. It can project sums of low or shifted
masked inputs scaled by powers of two. It tracks the set of possible
output bits of each summand, rejects overlap and groups fields by
input position and displacement. Each candidate sum has at most 512
expression nodes, with at most eight different projections per
comparison. Lean replays each multiplication as a machine-word
shift, proves all partial sums disjoint, and checks all 64 bit
positions of the grouped expression against the routed sum. Neither
a truncated example nor a shared implementation supplies a premise.

A signed upper test against a positive literal at most 256 contributes
a byte proof only with an independent lower bound on the same lookup
and arguments. For a word, an unsigned value below 2^63 establishes
nonnegativity. The compiler follows this property through branches,
recursive searches and selected fields. A sparse enumeration can
establish it at each emitted position by proving that the position
plus the remaining input length is at most 2^63. The current cell
makes that length positive. The increment and recursive descent
preserve the inequality without wrapping. A zero start requires the
actual source to satisfy the length bound.

The compiler can discharge this premise through the same capacity
rule on an internal prefix traversal. It can expose a constructor
helper whose fields are formal parameters, unfolding that helper
in the proof. The count argument must itself be bounded at its callers.
Static initializers support nonnegative literals, a bitwise AND with
a nonnegative literal on the right, and checked addition. An arbitrary
count argument can instead induce a visible input condition.

In `dynamic_block.hl`, the literal alphabet comes from
`take(widths, nl)`, with `nl` initialized to `257 + (s & 31)`.
The bound of 288 on this count holds before any further validation.
The enumerator starts at zero. A selected lookup returns a nonnegative
code or a nonnegative sentinel, so the branch that emits a literal
establishes its byte range. The result is `c_1_capacity_bytes`.
An unrestricted caller-supplied codebook can contain negative indices.

For a mixed stream the one-bit predicate also follows the unread
suffix through a block boundary and into the next header. In
`decoder.hl`, `c_0_capacity_bytes` and `c_1_capacity_bytes` apply
to the scalar and streamed readers against `frameSpec` for every finite
wire input and unsigned room. The comparison against `baseline` also
has `c_7_capacity_bytes`. These proofs cover any emitted prefix on
malformed input. Correctness of the wire format against an external
standard and the linked implementation remain separate obligations.

An unbounded traversal has a separate byte observation. With
`--lean-derive`, the same range analysis starts at the projected result
family even if no input supplies a capacity. A nonterminal must have
exactly one word and one recursive child, in either order. The family
has one such constructor. All other constructors terminate the stream
and retain their own fields. The range concerns only the nonterminal
words, including the entire prefix before an error.

`structural_projections[].word_fit` records the model theorem
`c_N_word_fit`, reference, ordered members and arity. The theorem
quantifies over every reference input. Each word of the reference
output has unsigned value below 256, and the same holds for every
projected member run. Discovery requires a proof without extra input
premises. Ingestion reconstructs the word projection on each constructor,
checks the conjunct for each run, and requires the actual reference range,
execution and member equality proofs. No capacity, publication adapter,
target write or extra claim ordinal follows. A separate count can coexist
with this property.

For example, `sliding_window.hl` compares `allBytes` with `payloadSpec`
before applying a caller limit. The input is an arbitrary envelope.
The proof follows literals from the block parser and copy values from
the checked history lookup through checksum inspection. The original
refinement retains the result tag. In particular, a checksum failure
can follow a nonempty prefix of bytes.

With `--lean-derive`, a composition of two or more linear traversals
can also supply `structural_projections[].traversal_bound`. The theorem
`c_N_traversal_bound` counts nonterminal constructors in the natural
numbers. Each pass stops, skips to its direct child or emits one cell
and recurses on that child. The proof checks both branches of a choice
with arbitrary values of the other arguments. Induction bounds each
result by its input. Transitivity and the original refinement transport
the bound to every execution of every group member.

The measure starts at argument zero. An optional `prepared` entry
selects a constructor, field and unary producer on that field. The
count then measures the producer's result, with zero on all other
constructors. Ingestion checks each constructor equation with the
producer abstracted so even a constant function preserves the choice
of field. For `payloadSpec`, the measured sequence is the action list
from `framedBlock(body)`. A compressed word can generate many actions.
This proof alone gives no bound on physical storage or linked writes.

The optional `sequence_bounds[].word_fit` identifies the model theorem
and its `_buffer` adapter. It discharges only `each_word_fits_one_byte`.
The original conditional theorem remains intact. `Ready.write` applies
the stronger contract to a projected call and a fitting destination.
Ingestion checks the request set, reference and direct proof dependencies
before folding imports. For every reported range root it also checks
each conjunct in the compiled package with Lean's kernel. Over exactly
the reference arguments, the theorem must give `Ready` for the projected
request, the corresponding reference call, the stream view and the
unsigned budget from the reported argument. An additional premise
on even one request prevents unconditional credit. A missing range
proof leaves the capacity and conditional output guarantees available.
No additional claim ordinal or linked result follows. Source extraction
remains trusted. A backend must still supply input correspondence,
live writable ownership, separation from other live data and agreement
of the actual stores, count and terminal with the model.

For `zlib.hl`, `observed(xs, n)` applies the limit to a stream whose
payload words are masked with 255. The round-trip theorem
`c_9_capacity_bytes` covers arbitrary finite input and all unsigned
budgets. This range proof covers the round trip through the writer.
The separate `c_8_capacity_bytes` covers the decoder on arbitrary
wire inputs, including malformed input. In
`ledger_bytes.hl`, two implementations refine a reference that skips
input cells, masks a transformed signal and may report exhaustion.
Its budget is argument 2 and its terminal payload can exceed 255.

In `history.hl`, recursive `at` and checked `load` return bytes or
256. Only the successful lookup is emitted. The resulting
`c_0_capacity_arg2_bytes` covers overlapping copies, short history,
bad distances and exhaustion. In `stored.hl`, `low` yields bytes
unconditionally, so `c_2_capacity_bytes` covers the decoded prefix
on arbitrary input, even when the last status is an error.
`c_3_capacity_bytes` covers its round trip. This does not discharge
the raw literal payload bound for every plan in the shared packed
decoder. Such a result still requires a proof about which payloads its
parser can produce.

`tests/lean/verification/stored.hl` instantiates these rules for a
zlib stream of stored DEFLATE blocks. The decoded prefix is a sequence
of low bytes followed by a status. The writer emits one block per
payload byte and ends with an empty final block. For arbitrary finite
inputs the reader recovers the normalized bytes and ends successfully.
Flipping bit zero of the last checksum byte instead yields the same
prefix followed by a checksum error. Neither result alone proves
interoperability. The reader also accepts multi-byte stored blocks.
Other compression modes, dictionaries, invalid lengths, trailing input
and premature end have explicit outcomes. A third claim compares
a streaming implementation with the limited scalar result on every
input, including arbitrary malformed input. The limit is reached when
another byte would be emitted. The reader still checks a final trailer
when exactly enough space was supplied. The independent capacity root
bounds the number of emitted bytes. It says nothing about the amount
of memory allocated for constructors or machine memory accesses.

An implementation may take additional inductive inputs of the same
or different families, interspersed with word arguments. Refinement
quantifies over their product in declaration order. The first argument
remains the induction variable. Every other public input is generalized,
so a recursive call can use the just-updated history or an advanced
cursor. Its first argument must still be a proper constructor child.
For counterexamples each input is constructed at its own declared type.
Only evaluations of both original calls on the same closed tuple
can refute the law.

With `--lean-derive`, the two results can enclose the traversals
in identical constructors. The compiler unfolds nonrecursive helpers
and checks each family, tag and field count. Exactly one field may
differ at each level. All sibling fields must agree by conversion.
The compiler proves equality of the two calls in the differing field
by induction and applies `congrArg` to rebuild the entire result.
A parameter used only in an enclosing field stays arbitrary there.
Every input to either inner call retains its type and its original
position at specialization. Changing a tag, a sibling or a recursive
argument requires a new proof of the full equality.

In `tests/lean/verification/history.hl` a span requests one byte per
step from a newest-first history. Each read requires a distance from
1 through 32768 and an existing byte. The byte becomes the newest
history entry for the next step. The result includes the exact prefix
and a terminal status. On a requested byte, an invalid distance takes
precedence over a full output. The fused traversal must refine
expansion followed by a limit for all spans, histories and word inputs.
This covers the copy operation after parsing. Decoding the match length,
negotiating a smaller window and refining a physical buffer are separate
obligations.

The search budget limits expressions and candidate lemmas, never the trees
quantified over by an accepted law. Two unequal evaluations on a closed
tree refute the claim. Lack of a lemma or unsupported code leaves it open.
Each traversal visits at most 192 distinct definitions with at most
64 active dependencies along one path. Reusing a callee
does not count it a second time. See [dynamic DEFLATE block evidence](dynamic-deflate.md)
for a parser, dictionary builder and bounded decoder checked together.

The framed example in `tests/lean/verification/zlib.hl` passes a packed
body to a shared parser for stored, fixed and dynamic blocks. To bound
recursion, the parser consumes one cell of a second copy of the input
tape per block. Each continuation starts after at least the three block
header bits. A stored block checks the complementary length fields after
alignment. An invalid pair reports `Length`. A compressed block can end
mid-byte. The unread suffix determines the next header or, after a final
block, whether more than seven padding bits remain. Only successful
boundaries permit continuation. Raw DEFLATE copies may reach back
32768 bytes. The frame reader carries the [RFC 1950 CINFO window](https://www.rfc-editor.org/rfc/rfc1950.html#section-2.2)
from the validated header through the trailer split. Both expansion
functions reject copies beyond that distance even if earlier blocks
supplied enough bytes. An invalid distance reports `Distance` before
checking for room to emit the next byte. An earlier `Full` still wins.

With `--lean-derive`, a structural projection can carry a
`payload_size` observation for a tagged result with exactly one
field of the input sequence type and only word fields otherwise.
The zero-based `tag` and `field` select that field. Its value is
`some ys` even for an empty sequence. Every other variant projects
to `none`. The full refinement still compares the original variants
and all their fields.

With `minimum_overhead = k`, the theorem `c_N_payload_size` proves
`span(ys) + k ≤ span(xs)` whenever the projection returns `some ys`
on input `xs`. Here `span` counts nonterminal constructors in the
natural numbers. The compiler checks shorter input shapes with
arbitrary words and proves the bound by induction over the recursive
reader and its fold. In `header.hl`, `k = 5` accounts for the flag
and four trailer bytes, including entry with the first byte already
supplied. The bound does not imply successful parsing.

When the fold starts with an empty payload at length `k - 1` and
each earlier step prepends its own input word to the previous payload,
`payload_size.slice` also records `trailing = k - 1`. On every successful
return the theorem `c_N_payload_slice` gives a nonempty prefix `front`
and a suffix `back` of exactly that length such that
`words(xs) = front ++ words(ys) ++ back`. Here `words` reads every
64-bit word in order. The prefix length can vary with the reader's
branches. The proof checks the word passed to the step as well as the
field the step stores. Changing or discarding a word can leave the
size bound intact while preventing this proof.

A projection with `preserves_input = true` instead proves that the
result projects to `some xs` for every input. All these theorems cover
the reference and every source execution of every group member.
Ingestion checks the observations on every constructor, including
the word and tail positions for slices, and checks the theorem types.
This evidence has model scope. It supplies no linked entry, byte range,
physical store or allocation guarantee. If an observation cannot be
proved, independent refinement evidence remains available.

For two right folds, `--lean-derive` can strengthen the induction
hypothesis with an invariant on the result of the shared suffix. Each
fold matches a word sequence with a nullary end and one recursive cell.
Both must recurse on the same child with the same unchanged word
parameters. Their steps can select different operands and call different
helpers. The common initial result must be a nullary constructor.

Discovery keeps partial results as terms over fresh words. At each
step it proves equality of the complete results and constructs evidence
for the next state. It can generalize a result tag to arbitrary fields
only if the two steps still agree for all fields and return that same
tag. The search considers up to 16 transitions before generalizing.
The theorem quantifies over all finite inputs. Lean checks the initial
case, the transitions and the final closed case on the actual equations.
A caller can reuse only the resulting unconditional fold equality.

In `trailer_reader.hl`, the reference multiplies each low octet by
its positional weight and adds it to the partial value. The imported
reader shifts and combines bits. Their steps can disagree on arbitrary
partial values with overlapping bits. The invariant proves equality
on all reachable values, including the exact pending count and word
for a truncated suffix. Once the result contains a body, every earlier
word is preserved. The header comparison computes the window by a
table on the three CINFO bits and packs the dividend with shifts and
bitwise union. The implementation uses an exponent and a wrapping sum.
Both use signed remainder by 31. The all-input comparison keeps all
bits of the carried word before shifting.

A constructor case may expose both an auxiliary fold and an argument
computed by a table. In opt-in discovery the compiler can check the
whole argument before splitting its branches. The same finite-word
rule must recover both expressions by substituting one masked operand.
The kernel checks equality on the full range of the mask. The
surrounding proof must still establish each test, every other argument
and the result of each branch.

Masking the carried word to eight bits before shifting is a separate
case. The unrestricted comparison is false. For example, with the next
word 8, phase −1 and carry −1, the dividend changes from −248 to 65,288.
The implementation reports a missing body and the masked reference
reports an invalid header. At the actual decoder entry the carry is
zero and each recursive reset retains only eight bits. When ordinary
composition fails, discovery can prioritize the requested callee at this
initialized call and prove its masked induction with separately checked
helper equations. Only those unconditional helpers can enter the shared
equality cache. Replay applies the induction at the actual arguments,
including the initial value. These source equalities provide no evidence
for a specialized private machine entry.

The caller does not have to declare the false comparison. After forward
composition, `--lean-derive` can match a worker to a unique callee in the
exposed reference using the same parameter and result types and the same
actual arguments. The candidate belongs only to this comparison. Its
proof must establish the seed, every recursive update and the result on
each constructor. The search can work back from the calls in the reference
through up to eight layers of proposed substitutions. This filters out
inner rewrites that could hide a larger application. Each retained step
still requires its own proof, including substitutions inside branches.

For example, the reference can weight the masked high octet by eight
instead of 256 in the divisibility test. Both coefficients have the same
remainder modulo 31. The proof checks the machine bounds before reducing
either expression. The two initialized readers retain the same output
and byte bounds even when the statement about arbitrary carry values
is absent. In the separate ticket example, a valid rewrite of a lane
identifier would hide the input of the complete label calculation.
The comparison uses the label equation at its original arguments.

`tests/lean/verification/block_sequence.hl` compares the block loop at
arbitrary fuel and unread tape with a traversal that appends action
lists. It also checks the packed entry that supplies both arguments
from the same octets. Earlier errors are terminal and both copy
distances and literal values retain their order. The `ordering` lemma
checks the implementation's join on arbitrary plans. The cursor law
compares joining with a recursive call on the extracted suffix to
calling the loop on the tape at the actual successful boundary.
The `flag` law checks selection on an arbitrary encoded bit and tail.

The sequence comparison above uses a shared single-block decoder.
`block_opening.hl` independently reads the final flag and chooses the
parser in low-then-high order. The implementation branches on the high
type bit first. The proof includes every shorter tape, arbitrary stored
words (including noncanonical bits), the returned plan and unread
suffix. The selected stored, fixed and dynamic parsers remain shared.
Replacing the implementation's opening call in the sequence comparison
uses this prefix proof and the append equation in the same induction.
The comparison still observes the complete plan. A later call can be
evaluated even when an earlier error discards its result.

`block_budget.hl` separately compares the framed entry with an entry
that extends its iteration allowance by an arbitrary tape. The
compiler proves a stronger statement over the projected fold. For
any unread tape, any two allowances at least as long as that tape
give identical results. At an empty cursor the result must be the
same with either an empty or a nonempty allowance. In the nonempty
case the next cursor must fit within the tail of the current input.
An iteration can therefore consume one allowance cell. The step may
pass its remaining allowance only to the recursive call. Neither the
result nor a branch test may inspect its contents.

With `--lean-derive` the compiler infers a natural number measure for
a linear recursive type and types carrying it. It counts a link in
the selected type as one and follows at most one carrying field per
constructor in other types. It checks each relevant helper for every
upper bound on all its carrying arguments. Returning the original
input cell can preserve the bound. Adding a link without a matching
input link is outside this rule. Lean checks the helper inductions,
the strict decrease, both allowances and the original call arguments.
`trace_budget.hl` uses the same proof with a different tail position
and a word result. This is a bound on iterations in the application
model. Stack space, allocation and machine costs need other evidence.

A second opt-in induction compares a reader with a structural
specification when a producer supplies both the initial cursor and
the iteration allowance. The compiler generalizes the allowance to
any list whose length covers the cursor. It checks that each input
constructor produces a nonempty prefix followed by exactly the
cursor on the recursive child, or by the empty cursor in a terminal
case. The two sequences may have different payloads. The induction
hypothesis applies at the tail of the allowance and the exact
remaining cursor, with a new length inequality proved in Lean.

A unary word observation needed by the reader may be constant on
the producer's image. Evaluating an empty input suggests a value.
An independent induction must establish it on all inputs before
the compiler can calculate observations of the intermediate
suffixes. The search reuses structural normalization and its limits.
It currently handles unary entries returning recursive data, at
most one recursive child per input constructor, and a linear cursor
with one empty and one nonempty variant. The tail field can occur
in any position among the word fields. `journal_cursor.hl` exercises
a tail in the first position and two kinds of ledger entry.

In `stored_sequence.hl` the mixed-block decoder uses the same tape
twice. The generated proof of `sequence` establishes the complete
literal stream and its end marker. The compiler derives byte
alignment of the packed suffix and checks the 48 bits for each
one-byte stored block and 40 bits for the empty final block.
Composing with `stored_writer.hl` connects the original stored
encoder to both readers at every output capacity. A separate claim
supplies an arbitrary 32-bit trailer (the low bits of an `Int`)
and checks the visible prefix and terminal result against an
independent weighted checksum. Output length and byte fit are
model facts. Physical buffer ownership, address bounds, allocation
and correspondence with a linked reader need separate evidence.

In `stored_faults.hl` any number of valid stored bytes can precede
a truncated length, a bad one's complement, a reserved block type,
a complete extra byte or a dynamic dictionary missing symbol 256.
The dynamic block is nonfinal. The input can contain any further
segments from this writer, including more errors. The header error
must take precedence over them. Both readers are compared with a separate
recursion over this input. It returns the exact payload prefix and
`Full` if another byte needs a slot. Otherwise the format error
wins even at exact capacity, independently of the supplied checksum.
The reserved block type maps to `Header` in these readers. The
distinct `Reserved` result is used for reserved symbols.

A single producer arm can also require several reader iterations.
Discovery resumes reduction at the remaining calls, expanding
another allowance link only when a reader still needs it. The
iteration count cannot exceed the length of the produced prefix.
Lean checks the length inequality and eliminates the empty case
at every step before using the induction hypothesis at the final
tail. Intermediate allowance payloads remain arbitrary.

In `interleaved_runs.hl` each input word represents four copies
of its low byte. A stored block provides the first copy. A later
fixed block reads that history at distance one and emits three
more bytes, including two that depend on the overlap. The next
stored header starts 22 bits into the pair of blocks, spanning
two octets. The proof follows both iterations, the final flag,
alignment and the exact literal or empty final block. It checks
the bounded result against the repeated payload, including a
limit reached within the copy.

`interleaved_stream.hl` feeds this writer to the unaligned reader.
It compares that reader directly with both earlier implementations
on the written frame and separately with the expected result.
The comparison with the scalar reader on arbitrary frames includes
malformed input. `channel_batches.hl` exercises one and three
reader iterations with a different tail position on a stream of
measurements. The proofs count iterations in the application
model. They give no bound on allocation or machine instructions.

For a cursor obtained by applying a unary traversal to another
producer, discovery can reduce the inner input first, then compute
the outer call on each suffix, starting with the last. Only a call
of the same function on the exact child in that case can reuse the
previous result. A size comparison skips incompatible candidates.
It cannot justify a substitution. The compiler still charges each
reduction to the same budget, and Lean checks the original equations.

In `grouped_blocks.hl` the existing grouper from `distance_writer.hl`
operates on arbitrary input words. One word needs a single stored
block. Four equal words use a stored literal, a fixed block with
three overlapping copies and an empty stored block for alignment.
The reader consumes three iterations across 112 bits in that arm.
The `output` law compares the scalar and streaming readers with
`observed` on the original input for every output capacity. Each
implementation retains the exact low-byte prefix and terminal tag.

A terminal constructor with no fields has no recursive hypothesis.
For such a case the compiler can evaluate the cursor on that
constructor, count its links and require at least one. It evaluates
the reader's first nonempty arm with the cursor bound to its second
argument. The first argument and every field of its matched cell
remain unbound. Reading any of them prevents this reduction. The
ordinary symbolic proof can still split additional allowance cells.
The generated proof checks the actual length against the original
budget, excludes the empty allowance and uses Lean's `cbv` on the
source equations under the arbitrary fields.

Discovery uses the same projected equations and evaluator as the
preflight for a closed command. The evaluator processes expressions
on an explicit stack and identifies constructor values by their
family, tag and complete ordered fields. A terminal reduction can
reuse a completed call of the same function on the same arguments
within the same induction. Each expression visit and cursor link
spends the existing normalization budget. This reduction accepts
at most 512 nested constructors and 1,024 active calls. Deeper
values can exhaust Lean's recursion limit even when discovery can
evaluate them on its explicit stack. Command preflight charges
every call, even on repeated arguments, and retains its separate
2,048-call and 256-level limits. Neither form of evaluation supplies
an assumption to Lean.

In `dynamic_runs.hl`, the last block has 104 bits and consumes one
unit of the allowance. Its dynamic dictionary describes a match of
length three and distance one. The preceding stored block supplies
the first byte. The next two copies read bytes of the same match.
Both decoders must return the entire visible prefix and terminal
status for every capacity. This example fixes the last dictionary
and quantifies over the run values and number of runs.
`dynamic_stream.hl` feeds those same frames to the unaligned
decoder and the bounded single-pass reader. Their comparisons
with `expected` keep the original capacity, even when it cuts a
copy in the middle. A separate
regression checks a dictionary missing its end code after an arbitrary
stored prefix. The caller keeps an earlier capacity failure or
reports the header error after delivering that prefix.

A reader can also reach a long literal sequence before the end of
the input. In a recursive arm, discovery can propose an equation for
a unary helper applied to the actual remaining cursor. It follows
a sequence of known cells and puts a fresh variable at the first
unknown cell or the end of that sequence. The helper can return
that variable unchanged, including inside a constructor. Matching
on it or using it in a word operation prevents this reduction. The
proof quantifies over the entire suffix. Lean checks the helper on
the original equations by `cbv` with the suffix still free.

The same helper may compute both the result and the next cursor.
The compiler can reuse its reduction only on a structurally equal
argument. A later reader iteration must reach the exact suffix of
the original producer before this rule applies. Lean unfolds each
earlier reader step separately, rewrites the helper on the input
reached there, and checks the remaining allowance and recursive
argument as before. The evaluation table is local to the induction.
Only completed calls with identical arguments can share a result.

In `dynamic_groups.hl`, a group of four equal words uses 192 bits.
The first block supplies one low byte. The dynamic block copies it
three times, and an empty stored block aligns the next group. The
`output` claim relates both readers to `observed` on every input
and capacity. The writer fixes the dynamic dictionary. These source
equations cover arbitrary sequences of groups and singletons.
In `groups_stream.hl`, the unaligned and single-pass readers each
refine `observed` on the original input and capacity. Comparisons
with the streaming and batch readers also use the same capacity.
These proofs do not establish general dictionary conformance or linked
execution. In `meter_stream.hl`, the next reading follows a
calibration page and a marker. The helper must preserve the sample
that follows the marker and everything after it.

In opt-in composition, the search can inspect the result positions
of one layer of constructor equations. A call there can suggest an
auxiliary induction even when the original entry is recursive and
its body remains folded until the constructor case. The compiler
rechecks the helper on every input, then checks the outer induction
at the original arguments. Neither a guard nor the goal supplies a
premise for the helper.

The `width` claim compares the exponent calculation with an independent
table on all three-bit CINFO values. `carried` reconstructs the body,
window and low 32 checksum bits for any octets and window. `distance`
checks both expansion functions on a single copy with arbitrary prior
history, signed distance, window and room words. Its observation uses
the same raw history lookup. It specifies an out-of-window failure
separately from an unavailable history entry, both reporting `Distance`.
All three claims are independent of the writer round trip. The
`expansion` claim compares arbitrary plans at every window and capacity.

`boundedFrame` compares bounded expansion and checksum inspection with
the limited full result for every packed input and every room word.
Errors include invalid headers, a requested preset dictionary, truncation,
invalid lengths, forbidden codes, unavailable history, trailing data and
checksum mismatch. The buffered split reserves the final four bytes for
the checksum. The shared parser is in the extracted execution equations.
The comparison assumes no well-formed input, but cannot detect errors
common to both uses of the parser. `transferred` checks the framed writer
and reader together for arbitrary input octets and output capacity.
The writer advertises 32768 bytes and emits one final fixed block of
literals. This profile supplies no preset dictionary.
Capacity counts emitted bytes only. Physical buffer and runtime resource
bounds need separate evidence.

A direct induction can leave a consumer applied to a conditional
producer behind a constructor helper. If simplification cannot recover
the public equation, replay unfolds data helpers while keeping word
lookups opaque. Constructor equations leave the consumer visible until
its argument has distributed over the condition. This works for
recursive and nonrecursive matches such as the catalog lookup in
`tests/lean/verification/catalog_lookup.hl`. The same induction and original
public equation must still typecheck.

Ordered guards in constructor equations compare signed 64-bit words
after evaluating both operands in source order. The execution trace
evaluates only the chosen arm. Constructor induction can discharge a
residual word equality with the same masked-input proof as scalar
refinement. The quantified payload variables include occurrences in
guards. Replay proves the equality over the original typed expressions
before using it to rewrite an induction case. The bound on table size
does not restrict recursion depth or the length of a stream.

If both sides use the same typed test, the compiler may compare both
continuations separately. Each branch must agree. This works even when
the scalar solver cannot decide the shared condition. For example,
`tests/lean/verification/header.hl` compares the actual zlib prefix reader
with a field-by-field definition over arbitrary streams and parser states.
Both use the same remainder check. The proof compares their outcomes on
both sides of this check and preserves the error, remaining stream and
window information. This comparison alone cannot detect a mistake
shared by both computations.

With `--lean-derive`, the independent `checkBits` claim compares the
second-byte transition against a reader that weights the first byte
by 8 instead of 256. For two comparisons with the same operator and
one common operand, the compiler can prove equality of the other
operands by the existing residue rules. Both remainders must have
the same positive constant modulus. Masks and nonnegative constants
supply bounds. The checker uses the **original** coefficients when
bounding every intermediate sum and product below 2^63. Only the
polynomial comparison may reduce a coefficient modulo the divisor.
Replay checks these bounds, the signed remainder, equality of the
guards and both continuations. The two readers still share the
trailer split and window calculation. Changing 31 to 29 in both
original readers loses `checkBits` even though `header` still holds.

The same opt-in comparison can align two word equality tests or two
disequality tests. For operands `a, b` and `c, d`, either `a + d = b + c`
or `a + c = b + d` suffices. All sums wrap at 64 bits. No order
comparison follows from this cancellation. Search flattens at most
eight addends on each side, respecting multiplicity, and greedily
matches individual terms and pairs under the structural budget.
Two disjoint operands sum to their bitwise union. A submask and
its complement within a mask sum to that mask. Replay checks
disjointness and the union, or containment and the exclusive-or,
at every bit position. It checks the original guard equivalence
and both continuations even when the test appears only in the
reference's outer definition. A failed match supplies no evidence.

If ordinary comparison fails, the compiler can factor out a small mask
already present in either expression. It considers at most eight masks
with values from 0 through 1023, using the induction budget.
Each insertion requires its own equality on all input words. Replay
recovers the original expressions with these equalities. In particular,
success on an eight-bit range alone supplies no evidence that an arbitrary
input was a byte. The same rules compare unrelated list filters with a
shared day-of-week guard in `tests/lean/verification/tickets.hl`.

For `tests/lean/verification/decoder.hl`, the scalar and streaming
readers have separate claims against `frameSpec`. The reference uses
the field-by-field header decisions, matches the envelope directly and
limits the resulting sequence of bytes and terminal status. A bad
capacity in one reader leaves the proof for the other reader intact.
A different reference terminal can invalidate both comparisons while
leaving the comparison between the two implementations intact.
All three comparisons quantify over malformed inputs as well. They
share the block parser, history lookup, trailer split and checksum
primitives. The reference specifies this codec profile. An error common
to all uses of a primitive needs an independent check on that primitive.

The decoder's separate `indexing` and `historyRead` claims check that
shared history lookup. The first compares one-based recursion with
zero-based indexing from the newest byte. The second compares the
actual load to an independent signed range check followed by that
indexing specification. The input is any history and any signed word.
An unavailable byte or a distance outside 1 through 32768 gives 256.
The entry at a valid distance contributes its low eight bits. The
negotiated window check in the caller is a separate operation.

With `--lean-derive`, a constructor comparison can use two additional
word identities. A wrapping subtraction gives zero exactly on equal
words. A mask test `((x - lo) & mask) == x - lo` with a contiguous
low mask `2^k - 1` describes the closed signed interval from `lo`
through `lo + mask` when both endpoints fit in the nonnegative signed
half. The proof checks these side conditions on the original literals
and proves the test for every word, including subtraction across zero.
Discovery uses at most 32 distinct simplifications per indicator and
charges extra copies to the induction budget. Replay checks the full
original predicate and both results. A conditional wrapper can use a
separately rediscovered induction in its result arms. Its guard stays
in the equation. No branch condition becomes a premise for the helper.

For an opt-in comparison of conditional results, expanding an
application that builds a sequence can duplicate its suffix at each
step. If expansion of either endpoint fails, the compiler can retry
with the same 131072-node and depth-96 limits, retaining applications
of forwarding functions that consume and return the result family.
The comparison checks the resolved function and all argument
equalities on each reachable branch. An incompatible result requires
a proof that the branch cannot occur. The builder remains in the
projected definitions. Lean checks the equality against the original
calls by conversion, with no hypothesis about the builder. When the
original expansion fits, that comparison keeps its remaining budget.

For opt-in structural saturation, a failed seed can retry the existing
rewrite search while keeping applications that occur identically in
the required result. Identity requires the same resolved function and
every argument. A call with different operands remains eligible for
rewriting. The second attempt uses the same eight-step, sixteen-trial
and 131072-node limits, including the checks for shared applications.
The proof still replays each substitution and the underlying inductions.
A common application contributes no independent fact. The ordinary
verification path skips this retry.

After a substitution through a case, the implementation can reach
a constructor whose fields have already reduced as far as possible.
The specification may still have a wrapper inside the same constructor.
If no further rule applies, the opt-in search can reduce the expected
value once under the remaining budget. The family, tag and **every**
field must agree after conversion. The final Lean equality still has
both original endpoints. This step supplies no new rewrite rules.

The compression regression extends `checksum.hl` with a writer that
appends the trailer while packing the last cell. For arbitrary bit
sequences, partial cells, positions and trailer words, it compares
the result with `annex(pack(xs, used, cell), check)`. At the frame
boundary both writers must produce `wrap(encode(xs), weightedTrailer(xs))`
on every input. This checks the prefix and the partial cell in addition
to the independent checksum. The literal encoder and bit placement
are shared. These comparisons concern finite source values and supply
no evidence about target buffers or the linked implementations.

If both direct rewriting and definitional reduction have stalled,
the opt-in search can use an equation inside a constructor induction.
It generalizes the pending state in the helper, finds a typed match
within a case, substitutes the matched arguments, then checks the
remaining equation with the induction hypothesis on a proper child.
The helper must pass direct induction without the surrounding hints.
It is emitted again in the consumer's proof. A helper cannot depend
on the consumer, another open goal or the success of a previous run.
This search has a separate 131072-node and sixteen-candidate bound.
Both layers count toward the 64-use limit on expanded proofs.
`journal_fold.hl` batches adjacent records and recovers their order
before computing a charge at an arbitrary rate.

With `--lean-derive`, a constructor case can use up to four universal
equations on either side of the comparison. At least one endpoint must
match on the structural input. For a recursive input, discovery looks
for a producer inside a consumer, such as trimming the history before
a window lookup. A rewrite must eliminate its head function or remove
a wrapper that it cannot reintroduce.

On recursive inputs a helper can also match a call at the result
of a constructor case, including a branch result. Such a direct
replacement must eliminate that head. The rule must apply to an
original case result without help from a previous replacement.
Discovery can prove the helper by checking a finite prefix and each
shorter input with the original branch conditions. It rechecks the
exact call arguments wherever it uses that equation. `switch_jobs.hl`
reads two switches per job, including either missing switch, and
concatenates the resulting messages in queue order.

When the input has no recursive fields, the cases need no induction
hypothesis. A helper can also take the input of its own law directly.
Its head must occur as a result in a case or be reachable through a
previous replacement. These direct replacements must eliminate their
head. On these inputs a later step may use a function exposed by
an earlier one only if both replacements eliminate their own heads.

Discovery tries each selected rule once. Lean's `simp` repeats rules
until none apply. To keep these consistent, a replacement cannot lead
back to an earlier distinct head. Rules for one head must be adjacent,
have different patterns and eliminate that head if there is more than
one. A rule that keeps its head while peeling an argument cannot take
part in a chain, since another rule could recreate the peeled argument.

For recursive cases, two rules that eliminate their heads can still
apply independently when the first mentions the second function at
incompatible arguments. Discovery requires one literal in the second
pattern to disagree with every call at that position in the first
replacement and its reachable definitions. A self-call may forward
that same parameter unchanged. For example, calls at mode 1 cannot
enable a rule for mode 0 if all recursive calls preserve the mode.
A computed mode or a reset to 0 prevents this argument. When discovery
cannot separate the rules, it skips the combination. The individual
helper proofs remain available.

Every helper has an independent proof in a `Cut_fold_` namespace.
Each use and its auxiliary inductions count toward the same 64-use
limit. The case proof cannot assume the outer goal.

In `tests/lean/verification/inspection.hl`, `statusLaw` replaces online
inspection by a traversal that computes a checksum and a separate
function that keeps the words and selects the terminal. It holds at
arbitrary starting registers. The `account` equation replaces that
checksum at the actual seeds 1 and 0 by weighted suffix sums. The
implementation masks the combined word to 32 bits. The reference
masks each half to 16 bits before combining them in the opposite
operand order. The bit proof covers all pairs of 64-bit inputs.

Only a successful end can become a checksum failure. All other failures
keep their exact status and all preceding words, including high bits.
This gives a comparison on every envelope. The parser and expansion of
the block plan are still shared. The argument starts at the typed
equations and supplies no machine-entry or physical buffer evidence.

In `meter_dispatch.hl` the same case rule checks the billed amount
at a particular initial meter value and preserves a caller-provided
fault code. The final meter is reduced modulo 97. The two calculations
place its low byte in bits 3 through 10 by masking before or after
the shift. Removing a needed helper or changing its arguments can leave
the containing comparison open while the helper itself still holds.

An equation used in a nonrecursive case may itself require a substitution
by a proved fold. Discovery can use a single fold at that site. When
the inner comparison is itself on a recursive input, it can use the
same four-equation procedure. That recursive case cannot start another
nested comparison. The compiler excludes the enclosing comparison in
both directions and charges the resulting equations to the shared
replay budget. In `journal_fold.hl`,
the live request calls the bill calculation. The proof of that call must
reconstruct the journal in insertion order before comparing charges.
The cancellation case remains independent of the calculation.

For the combined decoder comparison, `bit_order.hl` extracts each bit
of a low octet by its position. The reference supplies that tape as
both the iteration allowance and the input of the sequence reader from
`block_sequence.hl`. Its block continuation uses a separate append
operation. The resulting comparison covers the complete prefix,
terminal, unsigned capacity and byte fit for both decoders. The reference
still shares the individual block parsers, final flag, suffix operation
and expansion with the implementation.

Similarly, `Staged` sequential
producer/consumer decomposition peels up to seven nested suffix cuts (up
to eight sequential emission stages per constructor arm) under a bounded
524,288-unit normalization allowance, replaying each quantified stage
lemma in order from the child hypothesis outward (`packet_bursts.hl`,
`overlap_codec.hl`).

In `tests/lean/verification/sliding_window.hl`, `FoldSteps`, signed
subtraction interval propagation and backward congruence synthesis prove
a bounded-window single-pass zlib/DEFLATE decoder (`inflateSinglePass`,
fusing `room` output limiting, `window`-bounded sliding history and
online Adler-32 accumulation) equivalent to `frameSpec` over arbitrary
wire inputs, with `c_0_capacity_bytes` on the retained window and
`c_19_capacity_bytes` on the decoded output. `ring_telemetry.hl` checks
the same bounded-horizon ring and single-pass rolling modular seal rules
in an unrelated sensor telemetry domain, and `rfc_tables.hl` checks the
shared RFC 1951 §3.2.5 length/distance helpers and single-word packed
lookup tables against explicit specification tables.

The fixed-reader field tests in `compression_m3.rs` call the imported
`parse` on arbitrary suffixes. The two reserved literal/length symbols
286 and 287 and the two reserved distance codes 30 and 31 must produce
`Reserved`. The five-bit comparison covers all 32 distance codes. It
compares the full plan, including the immediate copy or the transition
that reads extra bits, its length, base, weight, final-block flag and
remaining tape. Both sides reuse the distance helpers and the parser
continuation. These entry equations leave the enclosing header and
the rest of the symbol language to separate proofs.

The fixed symbol comparisons also check the first seven bits, the
eighth bit given the previous seven, and the ninth bit given the
previous eight. These are three separate entry equations. The last
two quantify over all registers of the stated width, even ones that a
call starting at the first bit would never supply. The reference keeps
the original suffix at a block boundary and reuses the length helpers
and recursive parser. It does not combine the three entries into one
lookahead theorem.

For such comparisons, `--lean-derive` can recover a word assembled
by multiplying a partial field by a power of two and adding another
masked field. Each addition needs disjoint bit positions *at that
addition*, even if a later shift discards the overlap. Lean checks
the original expression tree with `Packed.sum`, `Packed.scale` and
the word-routing theorem before rewriting the result. A zero seed
contributes no positions. A shift of 64 or more across a path, a
non-power-of-two scale or overlapping additions reject this proposed
rewrite. Within a guarded comparison, Lean replays the larger field or
mask patterns first. For equal sizes it tries patterns with fewer
distinct inputs first. For example, when two fields come from the same
word, their masks may combine into a single mask. Rewriting that site
as fields from independent words would lose this form before
Lean could check it. The pass keeps the eight-packing limit and runs after
the existing mask comparisons. At a matching pair of constructors, a
masked comparison still checks every field and continuation.

In `tests/lean/verification/fixed_lookahead.hl`, `prefix` compares
the imported fixed reader on nine supplied bits with one descending
classification of the low nine bits. This separate equation quantifies
over every suffix, input word and final-block word. The reference puts
unused bits back on the front of the tape in wire order. At a length
code those bits can already contribute to the following fields. The
result compares the complete plan, including boundary, reserved and
short results. It reuses the length helpers and the parser for the
continuation. The equation requires nine available bits and starts
inside a fixed block.

If the two sides test a packed field in different orders, the opt-in
search can partition the proposed values of one mask through the two
decision trees. This attempt uses at most 1024 values and 131072
condition-node visits. Each split keeps the original guard. An empty
partition contributes indicator zero. The compiler independently checks
that the whole indicator is always one using a dominating bit mask, and
Lean rechecks the table and both original results. A read of a higher
bit cannot be dropped on the strength of the proposed partition.
For example, a queue rule differing only at input 8192 can agree on
every byte value and still fail this check.

Use `hale run --lean-derive tests/lean/verification/fixed_lookahead.hl`
for the boundary examples. The proof is over the typed source equations.
It provides no universal binding to a specialized decoder entry.

In `tests/lean/verification/distance_writer.hl` a pending suffix of
zero to three equal input words becomes one literal and a length-three
copy at distance one on the fourth identical word. A mismatch flushes
pending words as literals. The grouping theorem preserves the **full
input words**. Only the subsequent octet interpretation keeps the low
eight bits. The parser proof handles both literal widths, the extra
length and distance bits, the end marker and all terminal alignments.
The literal writer and the coalescing writer each feed the scalar and
fused readers. Both groups refine the same imported `observed` function
on every finite input and every room word. It retains the low byte of
each input up to the unsigned capacity, including the terminal status.
A capacity cut can fall inside an overlapping copy. Each group has
its own projection, length bound and byte-range proof. Changing one
writer's pipeline leaves the other group independently checkable.
Changing the common capacity in `observed` invalidates both groups.
These comparisons constrain the decoded results. The writers may
choose different encodings.
This is a fixed-code writer with a 32768-byte advertised window.
It makes no optimality claim and places no bound on runtime resources.
Use `hale run --lean-derive tests/lean/verification/distance_writer.hl`
to run with discovery enabled. `scripts/check-fixed-block.py` also
decodes emitted native and Wasm frames with the host zlib library.

The recursive comparison may use congruence for the same resolved
callee on pointwise equal arguments. In particular, the accumulator
passed through a recursive call can use an equivalent bit expression.
Each such equality needs its own proof. The rule never infers equal
behavior from matching signatures or common claims.
`tests/lean/verification/literal_run.hl` compares a scalar fixed-code
literal reader followed by a limit with a fused reader for arbitrary
sequences of wire bits. The result is the literal prefix followed by
truncation, end of block, a length symbol, rejection of a reserved code
or buffer exhaustion. It assumes the initial cursor is at a code
boundary and stops before length extensions and distances.

A residual constructor equation may depend on guards that differ
between the two sides. Discovery builds a word expression sufficient
for equality. Identical terms yield one. Unequal constructor tags
yield zero. Word comparisons, application congruence and the original
branch predicates combine these indicators. An unknown comparison
may contribute zero but cannot establish equality. Replay proves
`HaleIR.Structural.Certified` for both complete terms and proves the
indicator is one on every input. Both are required. This permits
unreachable error arms without discarding them or assuming input
validity. A failed sufficient condition does not refute the original
claim. Refutation still requires a disagreement on actual inputs.

For example, the second claim in `literal_run.hl` recovers the low
eight bits of every input cell after variable-width encoding, followed
by the end marker. Its proof needs to exclude the length, reserved
and truncated outcomes on the writer's image. The bounded reader
comparison covers all tapes independently of this round trip.

**Induction over groups of constructors.** A unary function over a
family with one recursive constructor and one or more terminal
constructors may require a longer induction step. Discovery tries
successive prefix lengths up to 16 with at most 32 cases in all.
At each length it checks every shorter ending, including the empty
prefix. Only the full prefix may use the equation on its remaining
tail. Every payload position has its own binder. The replay package
includes a lemma for each pattern and a structurally recursive
comparison theorem. Lean checks coverage and strict descent. Failure
to find a step leaves the claim open unless there is an actual
counterexample. These limits never restrict the input sequence.

With `--lean-derive`, the induction can also quantify over the
other parameters of two readers. They may change at every step,
including when one of them is another sequence of the input type.
Only the unconsumed tail of the input provides a recursive hypothesis.
The base cases check every possible shorter ending at arbitrary
values of the other parameters.

In `tests/lean/verification/width_groups.hl`, the optimized reader
counts down three positions per code length. The comparison starts
the scalar reader at bit position zero and the optimized reader at
three positions left. It quantifies over the entire bit tape, both
alphabet sizes, the remaining count and the previously read lengths.
The readers agree after zero, one or two bits followed by an end.
After three bits they either pass the same arguments to the table
builder or recurse with the updated count and list. The theorem
keeps wrapping word arithmetic. It assumes neither a positive count
nor a restriction on payload words. It makes no assertion for
arbitrary initial values of the internal phase registers.

**Readers at different positions.** With `--lean-derive`, two calls
of the same case function can have different concrete prefixes before
a common suffix. Discovery follows matching guards with one identical
arm. It searches the first operand for the exact other operand along a
unique recursive field, up to 16 constructors. It proposes one checked
reduction per constructor on the longer side. Each reduction retains
the other continuations. The comparison must still prove equality of
the actual results, including early exits, all caller arguments and
the unconsumed suffix. It assumes no induction hypothesis.

When the guards contain different word expressions, the compiler
can first prove a smaller expression equal to the larger one over
the original 64-bit inputs. It uses no branch assumption. Lean
replays that equality by congruence in the complete expression,
including every use in the guard and the reader arguments. The guard
path, reader, direction and number of steps must then agree. A field
mask that agrees only on the chosen branch is insufficient.

For a remaining guard, discovery can infer a finite range for a
shifted expression shared by every free variable occurrence. Lean
checks that masking it preserves all 64 bits, then checks the guard
for every value from zero through the mask. The routing comparison
keeps its 512-node limit. The table keeps its limits of 1024 values
and 524288 node visits. A failed entry in this overestimate cannot
refute a claim.

In `tests/lean/verification/packed_lengths.hl` the first two
code lengths occupy six bits of the third octet. The scalar path
appends both lengths to the reversed list, reducing the remaining
count twice. The packed path reconstructs the same list and reads
the same next bit. A four-bit field supplies the count minus four.
The proof checks all 16 possibilities. It covers both distance-code
limits and the complete bounded decode at the source level. It
supplies no evidence for a particular binary's loads or stores.

A comparison can also suggest an equality between two different
continuations. The compiler must reconstruct a universal proof for
the exact pair before using it. It matches every argument of the
initialized call, substitutes the result in the enclosing expression
by congruence, then checks the residual prefixes as before. It uses
no branch assumption to establish the substitution. The packed
reader test imports `width_groups.hl` to read all subsequent widths
and retains the original comparisons against the bit reader. The
table construction and payload parser are still shared. These
source comparisons supply no linked implementation evidence.

A guarded entry may start one reader through a wrapper and the other
through its worker with explicit initial arguments. If the ordinary
comparison fails, the final opt-in pass can select reader equations
for calls made directly in the guarded definition. The compiler
reconstructs each needed equation in a separate bounded search. It
checks the initial arguments, the residual input and every outcome
of the guard. Neither the reader's declared claim nor the guard is a
premise of that equation. Matching callers can reuse this proof under
the same limits on lookups and replay uses as the enclosing comparison.

**Replacing a callee in matching definitions.** With `--lean-derive`,
a comparison between two readers can also follow a change of callee
through matching wrappers and recursive cases. The compiler compares
the complete equations, including every constructor, word operation,
test and branch. At each level it can use one distinct callee equation
at any number of sites. Every comparison has to be selected within the
existing limit. The chain must end at a separately proved equation.
No pending equality can be used to justify itself.

Induction generalizes the other arguments. Corresponding recursive
calls must consume the same direct child. Their remaining arguments
must agree after applying the checked callee equation. Replay unfolds
the two callers at the matched constructor and uses the same universal
equation under their guards and nested arguments.

When a wrapper changes both a consumer and one argument, the
compiler first proves that the consumers agree on the original
arguments. It can then apply a separate equation to that argument
under the second consumer. Both steps are checked independently.
A second differing operand or a change to a nested argument blocks
this decomposition. This also works when a caller and callee have
different bounded sets of candidate comparisons.

In `tests/lean/verification/unaligned_widths.hl` the changed width
reader is used during header decoding, including in later blocks
that start between octets. The result comparison includes every
returned byte and terminal status for the supplied capacity. The
implementations share the table builder, fixed and stored payload
readers, block combination and bounded output routine. Agreement
with those functions gives no independent proof of their conformance
to RFC 1951 or of an implementation's physical memory accesses.

Run `hale verify tests/lean/verification/unaligned_decoder.hl --lean-derive --lean proof --check-lean proof`
to check the comparison through the zlib envelope. The two readers
start at the same header state. The first block is read from octets
and the later blocks start at the exact bit suffix. The comparison
includes the bytes returned before a bad checksum or a full output
buffer. The runtime example starts its second block at bit ten.

**Carrying a replacement through a traversal.** A recursive search
may replace a distinguished word when returning from a call. An
alternative implementation can carry the replacement as an extra
argument. With `--lean-derive`, the compiler can use the initializer
`k` in an ordinary wrapper to propose the following equation for
every replacement `r` and every input.

```text
worker(xs, args, r) = if reference(xs, args) == k { r } else { reference(xs, args) }
```

The extra argument can precede other parameters. Discovery requires
the wrapper to forward each original argument in order. It checks
every constructor and branch with wrapping word semantics. Residual
word calls can be treated as arbitrary values. Only calls with the
same function and the same operands can share one value. Lean checks
the universal equation and specializes it at `r = k`.

In `tests/lean/verification/symbol_reader.hl`, 513 means invalid
and 512 means that a longer code could still match. Even a matching
cell can contain 513 in an arbitrary table. The proof covers that
case. It compares both code-length and payload decoding, including
reserved distances, short input and the tape after the boundary.
Several callees may change in one branch. Each replacement requires
an independently established equation on the actual arguments.
The existing limit of 64 proof uses includes all branches. Recursive
calls can use the induction hypothesis only on the same child field.
This proves equality with the specified reader. It supplies no
separate guarantee about the wire format or a linked binary.

**Composition of pure calls.** When the implementation
and specification take the same intermediate input `p(x)` and pass
the remaining arguments unchanged, the compiler first tries induction
on an arbitrary value of the intermediate type. Replay specializes
this stronger theorem to `p(x)`. A malformed producer does not make
the comparison vacuous. Its calls still have to evaluate under the
execution projection. Both consumers could agree on a wrong producer,
so this rule alone establishes no independent property of `p`.

For a comparison of `h(p(x), y)` with
`k(q(x), y)`, the compiler may propose a unary function `m` whose input
and result types connect the two intermediate values. The remaining
arguments `y` are the same arbitrary inputs in positional order. Two
independent inductions must establish

- `h(z, y) = k(m(z), y)` for every intermediate value `z` and every `y`
- `m(p(x)) = q(x)` for every input `x`

Replay specializes the first theorem at `p(x)` and transports the
second through `k` with the **same** `y`. The kernel checks the resulting
equality against the ordinary entry points. Matching types only guide
discovery. The compiler checks the entire dependency closure of each
candidate and includes the successful candidate in the execution
projection. No other claim becomes a premise. Direct induction runs
first. When that fails, at most eight typed candidates are considered,
starting with the functions already needed by the comparison.

The optional multi-round structural comparison can reuse an independent
equation assembled by the ordinary substitution pass. Each such pass
rediscovers the proposed helper proofs without access to the worklist.
Its equations are candidates, never unproved premises. The selected
proof tree is rebuilt against the same typed definitions. Both the
worklist uses and the helper proofs in these substitutions consume the
64-use expansion budget. The same ceiling applies to a conditional
comparison. Each occurrence costs one, plus the auxiliary equations
for its folds, compositions, stages, builder summaries and iteration
bounds. A repeated substitution pays for each copy. The checker
reports the first excess use and leaves the comparison open.
A binary word operation retains its operator
and both operands as a typed application during matching. No arithmetic
law follows from its symbol. A change of operator or operand requires
fresh evidence. Conditional terms outside the supported projection
leave their dependent comparisons open.

The structural worklist selects up to 32 projected function pairs in
model order. When that limit omits a pair and a comparison remains
open, `--lean-derive` can retry once. It collects functions and sorts
from the comparison and selected pairs with the same signature. It
excludes candidates requiring absent input sorts or whose two forwarding
paths both lead to case functions outside that set.

If that selection still overflows, the compiler narrows it before the
retry. It starts at the two endpoints and follows selected pairs that
share an endpoint. It collects the functions they call and fixes the
input sorts. An eligible pair can expose another producer, so the
compiler repeats this collection over the original bounded batch until
the set stops growing or it has made one pass per pair.

- For a case definition, the reference must reach a collected function
  or a terminal or unresolved forwarding path.
- Between two forwarding definitions with the goal signature, the
  reference must occur in the collected functions. A common case
  definition can still connect two different implementations.
- When neither endpoint occurs there, a forwarding call such as
  `read(write(xs))` needs its immediate argument producers, including
  `write`, in the set. Sharing only the reader is insufficient.

If the narrowed set still exceeds 32 pairs, the compiler filters
forwarding pairs once more. It drops a pair when neither endpoint
nor either immediate callee belongs to the collected functions. For
a pair with the goal signature, it also drops an uncollected caller
that passes another call as an argument. A shared specification alone
can attract unrelated pipelines. The filter runs before the same
bounded retry and leaves fitting selections unchanged.

When both selections still overflow, the compiler also looks at the
first structural argument in specializations such as `read(make(x), 4)`.
It follows first arguments through the nested calls. It prefers a path
starting at the original structural input over one starting at another
parameter or a constant. An endpoint in the original peer dependencies
is exempt from this filter. The compiler tries this filter on the
narrowed selection, then together with the forwarding filter if needed.
This keeps separate tests of individual parser states from displacing
writer and decoder comparisons in a large package. The selection limit
stays at 32. Every retained equation still needs an independent proof.

A forwarding wrapper can have a different signature from its
consumer. For example, `read(xs, n, w)` may pass `supplied(xs, w)`
and `n` to a two-argument decoder. If the selection still overflows
and omits the requested pair, the compiler can apply the same
forwarding filters to both the wrapper signature and its immediate
consumer signature. This requires a nested call as an argument.
The compiler keeps that alternative only if the requested pair now
fits. This is a choice of inputs to the existing search. It adds
no proof rounds or premises.

If the last selection still overflows and fails to prove the goal,
the compiler can retry with the original dependencies of the caller,
before adding any suggested comparisons. It retains comparisons at
the goal result type. At other result types it keeps only entries
that occur in the dependency set or directly apply a function from
that set. This preserves specializations such as a bounded lookup
on a truncated history.

If that selection also overflows, the final retry can filter wrappers
at the goal signature. A wrapper that returns another call must share
an endpoint with the goal. Direct definitions of that signature still
count toward the limit, since there is no separate callee to distinguish
them by. Other result producers on the dependency path are retained.
For a suggested specialization at an intermediate result type, the
first argument must lead back through nested calls to the wrapper's
first input. Either the specialized operation or the reference must
occur on the path. This lets a checksum implementation be compared
with a reference used by the decoder, even when the decoder uses no
such wrapper. The entire selection must fit and contain the requested
pair. No successful selection is displaced.

These filters select suggestions. The retry keeps model order and the
32-pair limit. A plan is shared only for the same selection. Each
caller reconstructs its own proofs. A missing equation can leave the
dependent comparison open, and a remaining overflow still reports the
selection limit.

When an ordinary comparison differs at just one call inside several
shared applications, the compiler can follow that argument to the two
producers. It keeps every other operand, the input order and the full
tuple passed to the producers. For example, comparing
`deliver(p, read(a(xs), n, w))` with `deliver(p, read(b(xs), n, w))`
requires a universal proof comparing `a` and `b`. A difference in
`w` prevents this substitution. A common guard can enclose two such
changes. Each changed arm needs a proof without the guard as a premise.
Lean applies the equalities in the original contexts. If another
implementation supplies an intermediate result, the compiler must
also prove its comparison with the requested reference.

With `--lean-derive`, an overflowing selection can miss the producer's
own dependencies. On the final narrowing pass, an unrelated caller
that uses the same consumer on a different input no longer displaces
the producer. If the comparison still fails, the compiler considers
declared peers with that exact call structure and reference. It can
reconstruct each needed comparison from its own bounded selection.
This search descends only to a callee and spends at most 64 additional
lookups and expansions across alternatives. Each selection still holds
at most 32 pairs. Each independently reconstructed comparison checks
both endpoints under the structural depth and 192-function limits.
The emitted union can contain more functions than a single traversal.
Shared definitions occur once in dependency order. The entire replay
tree must still fit the 64-use limit. No declaration or prior verdict
is accepted as a premise.

If selection still overflows, the compiler can narrow the proposed
equations to pairs whose two endpoints occur in the call trees being
compared. A reference comparison can also need equations returning the
same result type or specializing a helper used on one side. The compiler
only retries a selection that fits in full. Definitions and operands
stay unchanged.

Narrowing can expose an intermediate comparison beyond the first
32 pairs. If the selected set fits but fails, the compiler can follow
one layer of those references whose result type differs from the goal.
It retains the original input sorts and retries only when the new
selection contains every prior pair, adds at least one pair and still
fits. Discovery rechecks the equations from their definitions.

In `supplied_trailer.hl`, one writer uses a fixed block for the copies
and the other uses a dynamic block. Each reader must produce the same
bytes and terminal status as the independent weighted checksum
specification on the low 32 bits of the supplied trailer. The direct
comparison uses both readers at the same input, trailer and capacity.
A capacity failure before the last byte takes precedence over a bad
checksum. This covers frames from these writers, with no assumption
that the compressed bytes agree. It gives no additional linked claim.

A comparison through a second implementation needs both the changed
call sites and a proof that this implementation meets the requested
specification. At the outermost comparison the compiler checks that
last prerequisite first. If it fails, the compiler can skip spending
lookups on the differing call sites. The proof still uses the original
order. The final step applies to the entire input tuple, after all the
call sites have been justified. An unsuccessful alternative contributes
no facts or dependencies. The 64-lookup and 64-use limits still apply.

`trailer_stream.hl` uses this search to compare the unaligned and
single-pass readers of the dynamic frame with the scalar reader of
the fixed frame. Each path also has its own comparison with the
weighted checksum specification. These results concern the returned
bytes and status, including truncation before a checksum failure.

When imported claims compete for the same frontier, a focused retry
can also select equations declared together. The compiler first
finds every source unit in this claim table declaring the requested
ordered pair. It takes the union of the comparisons declared in those
units in model order. Both the set of units and the full selection
must fit the 32-entry limit. Definitions can be shared by several
importers. Provenance selects candidates only. The compiler still
reconstructs the proofs from their actual equations. This retry and
the preceding attempts share the 64-lookup allowance.

An imported comparison may need lemmas from the files that define
its callees. If the ordinary and declaration-local selections fail,
the opt-in search can try the comparisons in the source units defining
the functions in the two checked call trees. The model and claim table
have separate provenance stores, so the compiler compares source paths
and content digests across them. It only retries a complete selection
containing the requested ordered pair and at most 32 pairs in total.
All proof, traversal and replay limits still apply.

If a caller changes a consumer and one operand, their declarations
can run in opposite directions. A final opt-in attempt can use a
comparison declared in reverse after reconstructing its universal
equality in the original direction. Replay applies symmetry at the
exact call site. This lookup cannot descend further in reverse or
reverse a conditional induction hypothesis. The unchanged siblings,
full argument tuple and result type are still checked.

Within one evaluation of an immutable model and claim table, the
compiler can reuse up to eight recent focused worklists. Reuse
requires the same ordered selection of pairs and the same overflow
state. Each caller still reconstructs its own proof and dependencies
under its own limits. Independent replay starts with a fresh evaluation.

A declared comparison with a third implementation can connect two
readers that use different private helpers. To prove `f(xs, n) = g(xs, n)`
through `h`, the compiler reconstructs both `f = h` and `h = g` for the
entire input tuple. A caller can use this argument at the particular
operands of a nested call. The last opt-in pass can also reconstruct
`f = h` and `g = h` and use symmetry for the second equality. Both are
universal equations for the complete result. Proving selected predicates
about `f` and `g` does not suffice. Neither leg can pick a new middle
at the same level. On the first leg of a comparison with a common
reference, a strict callee can itself use an intermediate equality.
Both proofs share the 64-lookup allowance with the callee search,
and every use still counts toward the replay limit. A repeated isolated lookup on this
model can return a cached failure with its original diagnostic. Each
lookup still consumes budget.

For a direct comparison of callers with different callees at the
same operands, the two callee declarations can go through a third
function even when no claim compares the callees directly. This
fallback applies only at a strict call in the original comparison.
It cannot introduce such a pair while trying a different caller.
Replay reconstructs both equations and applies congruence at the
actual operands. The caller contributes no premise.

For a single implementation forwarding a call to another function,
the two bodies together can exceed 192 definitions. When both bodies
are applications, the opt-in pass can visit each root independently
and attempt only the call substitutions described above. Each
traversal checks every dependency of its root, including both arms
of every conditional. New intermediate functions must pass the same
checks. Only complete orders are combined. If a root exceeds a limit
or there is no substitution proof, the original refusal stands.

In `packed_stream.hl`, `onlineAgreement` compares the unaligned and
single-pass readers through the scalar reader on arbitrary input,
including malformed frames. The `streaming` claim also changes the
writer. Both writer outputs must be equal at the original arguments.
The `result` claim specifies the emitted prefix and termination for
every finite input to the coalescer and every room word. Separate
claims start from an arbitrary stream of supported match batches.

When a caller proof exceeds 64 uses, the compiler can substitute
its actual operands into an unconditional chain of equalities. It
composes the surrounding expressions and preserves the order and
direction of the steps. A restricted use or a split on a constructor
stays in its own proof. The compiler counts every remaining use in
the resulting proof, including repeated occurrences, and applies
the same limit again.

If the chain is still too large, aligned comparisons can unfold
nonrecursive wrappers in the constructor proof. Both sides must
agree after the proposed call replacements. For a single nested
equation the compiler checks the actual operands, any matching guard
and its other branch. It may expand a forwarding application at
those operands. It rejects competing rewrite heads and chains that
reintroduce a head through the selected definitions. The compiler
charges definition visits to the normalization budget. Replay uses
the generated definition equations and proves each remaining helper
independently. Recursive steps and repeated uses still count toward
the same 64-use limit.

A further composition can exceed this limit when its callee already
unfolds some wrappers. If two remaining wrappers directly call the
two sides of a single universal fold equation on identical operands,
the compiler can unfold both wrappers and keep the fold equation.
Either orientation must refer to those exact functions. It checks
the resulting set of rewrite heads and definitions again, charges
each body to the normalization budget and recounts all applications.

The final opt-in substitution pass can use a universal comparison
at a forwarding call, then search its result for one more declared
equation. It instantiates the reference body with the actual operands.
All matched parameters must be bound and all occurrences of the same
term in the selected context receive the same replacement. The entire
result after substitution must match the requested reference body.
Both comparisons need independent proofs in the current program.
Neither can rely on the caller as an assumption. The usual candidate,
expansion and replay limits apply. Lean checks both equalities and
their endpoints by congruence and transitivity. This step creates no
source declaration or worklist fact.

The inner comparison may also finish at the named reference
applied to its complete argument vector. A final opt-in attempt can
reuse an unconditional comparison inside a conditional result. It
opens forwarding definitions, retains the test and both branches in
the context, and checks the full result after substitution by
definitional reduction. No assumption about the guard is available
to the callee. The proof includes the intermediate reference and its
dependencies even when neither original function invokes it directly.
This attempt cannot request another guarded substitution.

If that guarded equation is itself needed by another comparison,
the final opt-in pass can reconstruct the declared pair in its
own dependency scope. A declaration selects candidates only.
The proof must include the complete derivation at the actual
arguments. The pass skips back edges to pending comparisons in
either orientation and shares the existing search depth, expansion
and replay limits. A guarded substitution cannot recursively ask
for a guarded substitution.

An aligned constructor can call a function whose comparison itself
needs a declared intermediate. If the ordinary attempts fail,
the last pass can reconstruct this comparison for a strict callee
of the original implementation. Helpers reachable only through a
different implementation do not spend this additional search
effort. The same lookup budget applies throughout. A pending
comparison in either direction supplies no fact. In particular a proposed peer cannot justify a
result by pointing back to an earlier caller seeking that same result.

When the replay still exceeds 64 uses after unfolding wrappers,
the compiler can compose unconditional substitutions inside a
constructor's callee. It uses the callee's parameter slots and keeps
case hypotheses inside their original proof. Two stages can also
apply the same universally quantified continuation lemma when one
substitution matches its premise and both sides of the equation.
Each constructor field needs an argument of the same sort. Repeated
fields must agree, parameters remain fixed, and the two suffix slots
must retain their roles. Lean applies the lemma to the actual fields,
the two suffixes and their continuation proof at each site. The
compiler recounts the resulting proof under the original limit.

For a declared comparison, the final opt-in pass can follow different
numbers of forwarding definitions on the two sides. It substitutes
each actual tuple in the next application and stops at a repeated
head or a body other than a returned call. A declared equation may
connect two such calls only if all their arguments agree by
definitional conversion. The proof uses the actual arguments and
the declared orientation, with symmetry when needed. At a strict
callee the pass can also connect the two ends of a chain through
one additional unambiguous declared comparison. Every link needs
a proof in the current scope. The existing limits on candidates,
expansion, normalization and depth apply.

If the resulting proof still exceeds 64 uses, the compiler can
remove adjacent applications of one universal equation in opposite
directions. The functions, complete argument tuple and enclosing
expression with its result slot must agree up to definitional
conversion. Restricted applications stay in place. Lean checks
the remaining chain at the original endpoints and the compiler
counts all remaining uses against the same limit.

Two induction cases arise in `frame_readback.hl`. A recursive test
can expose a conditional inside an equality. The compiler distributes
the test across both results and checks each constructor case. Lean
reduces the corresponding decision instance as well as its value.
A constructor case can also use a map through a consumer when the
other operands are unchanged. The helper equation can require one
further fold induction. Its output map cannot reach the consumer,
and the consumer cannot reintroduce the input map. This proves
that masking a frame before parsing preserves the observed result,
including malformed input. No guard is assumed true.

For a constructor result that exhausted structural normalization,
opt-in induction can leave pure word functions on word arguments
unexpanded. Applications compare by function identity and reduced
operands. A matching initial state can be generalized only if the
inductive step proves the same equation for every constructor.
The original functions remain in the replayed program. The
normalization allowance for this attempt is unchanged.

Lean's runtime permits 244 constructor tags with fields in one inductive
type. For a larger union of functions the emitter groups requests into
indexed families of up to 244 constructors each. The original request
names unfold to pairs of constructors. The source interpreter still
matches each function and its ordered arguments, and every function
retains its execution theorem. The command observer limit is unchanged.

The combined symbol-reader test compares two ways of searching the
dynamic tables through the rest of an unaligned block sequence. It
retains all imported comparisons, including the separate checks against
the scalar reader and the frame specification. The input bytes and room
are arbitrary. Equality includes the exact output prefix and terminal
on malformed input. A further comparison passes the direct fixed-code
writer's frame to this reader and proves the exact bounded round trip
against the normalized input. This covers arbitrary words and capacity
under the model's wrapping semantics. Linked calls and physical memory
need separate evidence.

In `tests/lean/verification/mixed_decoder.hl`, the first block uses the
mixed reader and the remaining blocks use the common continuation.
The claims compare the complete output with the single-pass decoder,
the scalar decoder and the frame specification on arbitrary input and
room. They cover the bytes preceding an error as well as the terminal.
The combined test also checks a literal writer with an arbitrary
supplied trailer. The model proves the unsigned length bound and byte
range. Publication requires a fitting address and capacity. Linking
still requires a matching input image, owned writable space disjoint
from live inputs, and evidence for the stores, count and terminal.

In the combined compression test both decoders read the output of
`compress(xs)` with the caller's room. The round trip compares their
full results to `limit(normalized(xs), room)`, including the prefix
and status when room runs out. This uses the writer equations and the
comparison between the two readers. A changed initial checksum or a
changed room in one caller can refute the round trip while leaving the
individual comparisons intact. The result concerns the typed equations
and does not assert physical writes or linked entry correspondence.

The `octet_writer.hl` example packs fixed Huffman literal codes directly
into octets. It starts with the block header in the low three bits.
An eight-bit code keeps the current bit position. A nine-bit code
advances it by one and can fill a second octet. The payload comparison
includes the seven-bit end code and padding. The frame comparison
also covers the wrapper and checksum. Both readers must still return
the specified prefix and terminal for every finite input and room word.

```sh
hale verify tests/lean/verification/octet_writer.hl --lean-derive --lean proof --check-lean proof
```

For traversals with matching literal initial arguments, proof search
can specialize one control word while quantifying the other word
arguments. Starting from the initial value, the compiler collects the
literal successors in recursive calls on direct children. Lean checks
all those cases together by structural induction, including the
terminal constructors and every argument to the next call. In this
example all eight positions are reachable. The carried word is arbitrary
in the induction and initialized by the caller. Bit identities use the
same wrapping word operations as the original equations.

During this induction each call reduces its arguments before entering
the body. The reducer can reuse these results when a formal parameter
occurs repeatedly. It charges each copy to the normalization budget.
A residual call, or either side of a call distributed over a conditional,
uses the original induction variables. Callee slots never change the
identities of these variables. Replay still unfolds the original equations.

In `packed_matches.hl`, the same induction covers fixed literals and
12-bit and 13-bit fields. The arbitrary-symbol equation compares direct
packing with a bit stream. An independent comparison specializes the
fields to the length, distance and extra bits of `overlap_codec.hl`.
The frame and round-trip equations cover every finite sequence of
the supported batches, or every finite input to their coalescer, at
every room word. This does not assert that other fields form legal
length/distance pairs.

This search admits up to 16 distinct control values, with no bound on
the input length. A symbolic successor or a case that fails to match
leaves this route open. Exceeding the limit reports `structural_phases`
when no earlier limit explains the failure. These are source comparisons
with the supplied encoder and readers. Physical storage, linked execution
and conformance to an external format specification need separate evidence.

The supplied-trailer test compares both decoders on
`wrap(encode(xs), w)` for every finite octet sequence, room and
trailer word. The reference emits each low byte, then reports
success if the independently weighted checksum equals the low
32 bits of `w`, or a checksum error otherwise. The output limiter
applies to that whole result. If a byte still needs to be emitted
when the room reaches zero, the result ends in `Full`. Merely
reaching zero after the last byte leaves the checksum decision
intact. The theorem covers arbitrary trailers on a valid literal
payload. The separate decoder comparisons cover arbitrary input
frames with the shared per-block parsers.

When forward saturation over the declared pairs leaves a selected
structural comparison open under `--lean-derive`, the adapter runs
bounded backward decomposition and intermediate lemma synthesis over
the same typed projection. Any comparisons already established by
forward saturation retain their derivations unchanged. Synthesized
intermediate equations over function applications, constructors and
opaque binary word operations are checked in the structural IR,
instantiated with typed value arguments, and expanded into nested
congruence and symmetry steps within the same 64-use replay budget.

A consumer can duplicate its input many times after unfolding.
If the selected comparison is still open, the compiler can instead
compose equations at the original call. Suppose a checked caller
returns `g(q(xs), n)` and agrees with the requested reference on
every input. To prove the same comparison for `f(p(xs), n)` the
compiler requires all of the following.

- The consumers are identical or an independently checked equation
  equates them on every input.
- Exactly one operand differs. Both producers receive the same tuple
  and each is proved equal to the same reference function on every
  tuple. Every other operand, including the room, must match.
- The proof of the checked caller and all needed equations can be
  reconstructed from the existing checked facts within the 64-use
  budget. This step adds no facts to the worklist.

Lean checks each application, including the reversed equality for
the second producer, by congruence and transitivity. This requires
equality of complete returned values. Shared predicates or effects
alone give no such equality. In the two-writer test the common value
is the full frame. Both readers must return the specified prefix and
status for either writer and the original room. The equations cover
finite inputs, with the same bit placement and literal encoding in
both writers. They give no linked execution or allocation guarantee.

A capacity proof may follow nonrecursive forwarding functions as
long as the same budget argument reaches the limiter. Replay applies
the limiter bound to the specification entry with its original
arguments. Arithmetic on that slot requires a separate proof.

Structural returns have a separate execution projection.
`HaleIR.Structural.Code` uses the resolved typed requests in this
claim's dependency closure. A request carries actual argument values.
The body matches the first argument when the source inspects its tag.
Each `bind` evaluates its left operand before passing that result to
its continuation. Calls evaluate arguments in positional order and
require a derivation for the requested body. A guard evaluates just
the selected branch. Word primitives use `HaleIR.eval` on their
evaluated operands and positive-literal remainder uses signed
`BitVec.srem`.

`c_N_projection` proves that the terminating evaluations of each
request have exactly one result and that this result exists for every
input. The proof relates the evaluation to its separately emitted
equation. Self calls use induction on an immediate recursive child.
The theorem also transfers the proved equality between each member
and the specification to all their possible returned values.
`Projects.substitute` permits distinct request types and bodies.
It requires equality of the observed values. No statement about
allocation, termination under a stack limit, elapsed time or the
command's output follows. The projection inventory is stored in
`structural_projections`. It records the request indices within
this package and the resolved function names.

With `--lean-derive`, this projection can also establish an invariant
at every reachable invocation of a recursive worker. The entry must
pass a caller word and a nullary constructor for one additional data
argument. Every self call must preserve that word and obtain its new
state from a helper that returns the same constructor when the word
equals a fixed literal. Discovery inspects all arms, including nested
arguments. A missing or inconsistent reset leaves the ordinary return
projection intact.

`HaleIR.Structural.AtCalls` pairs a `Runs` derivation with a property
of every request reachable by `HaleIR.Structural.Makes`. It follows
calls inside helpers and uses result uniqueness to pass the actual
value to each continuation. The generated conjunct of
`c_N_projection` states that every worker call reached from the member
has the original word and, when that word equals the literal, the
initial constructor. Other word values impose no restriction on
the carried data. The conclusion is about source execution. A target
binding still needs to check the corresponding frame and transitions.

The structural program's optional `command` records the arguments of
the equality assertions and the final signed print in an ordinary
free `main`. Each `Value::Apply` uses the program's function table.
A `Value::Construct` carries the family and the variant index in that
family. Neither index is a position in a claim's dependency list.

The command accepts immutable locals, `std::test::assert` on word
equality or `std::test::assert_eq_int` with a literal message, and
one final builtin `println` of a word. `equalities` preserves both
operands in source order. The first false equality prevents the
print. `printed` is the argument expression even when the command
would fail. The projection never assumes a check passes.

The same typed reader projects the operands and constructor fields.
It substitutes every local with a closed value and validates all
called definitions, including unused initializers. `order` gives
the checked dependency indices with callees before callers. Closed
expressions allow 96 levels and the entry allows 4096 nodes counting
each expanded use and each initializer. The projection rejects
additional effects, other statements and unresolved calls. An absent
command leaves the independent return and projection theorems intact.

When the entry calls a member or the reference, the claim's equations
cover all its dependencies, and it has at most 64 equality checks,
`c_N_command` proves `HaleIR.Structural.Command.Projects`. This root is
listed under `command` in the `structural_projections` row.
`HaleIR.EquationsN.command` contains the ordered checks and the
signed print argument. `commandResult` expresses the expected
outcome directly over the same closed inputs and equations.

`Command.Executes` evaluates each operand with the same `Runs` relation
as `c_N_projection`. It continues only on equality. A failed check
gives `none` without evaluating the rest of the command. Reaching the
printer gives `some w` for the argument word. The theorem shows that
each possible outcome equals `commandResult` and that this result
exists. It does not establish host rendering, status, allocation or
the diagnostic emitted on failure. A Wasm entry's return value and
the process status propagated by its host are separate observations.
Reading the entry and substitution of immutable locals remain trusted.

Where the command uses a proved member, `c_N_outcome` transports the
same execution relation to `specifiedResult`. The compiler replaces
member applications in the observation by the reference at the same
arguments, using the universal member equations. It retains ordered
checks except those whose operands become identical. The program and
its execution evidence are unchanged. `Command.Projects.compare` requires
equality of the complete optional results for two projected commands
even when they use different request types. It gives equivalence of
their sets of outcomes in this fragment. A shared claim alone supplies
no such equality. Both roots remain separate from linked evidence.

For a structural claim returning a word, `c_N_print_I_as_R` applies
`HaleIR.PrintsWord.transfer` to each member request `I` and the
specification request `R`. The adapter supplies one decoder per
argument from the same host input. Its precondition must cover
successful decoding and any target resource requirements. On that
domain it must establish both

- `member_execution`, a `Runs` derivation for request `I` on those
  arguments with the adapter's word as the result, and
- `prints_word`, a `HaleIR.PrintsWord` proof that the target command
  prints that word and exits successfully on the same host input.

The transfer uses uniqueness of ordered execution to identify the
word with the member's return, then uses the proved return equality
to conclude `PrintsWord` for the specification. Both observations
and the precondition are unchanged. Raw command events alone leave
their rendering and the behavior of the target adapter open.

Each `structural_projections` row lists these conditional roots in
`word_transfers`, with indices into its `functions` table. The field
is absent for constructor-valued returns. `ingest-lean --package`
checks the indices and premise labels. Before folding imports, it
compares the full function index set with the projection's request
types and direct execution proofs. A print transfer must use its
stated request, reference and member equation. For a closed command,
the request indices in its code must match the functions in its
result and the execution proofs used directly. A transported outcome
must use that command proof and the member equations for its
replacements. Ingestion imports the compiled package and checks each
reported command or outcome against its complete type without extra
premises. It reconstructs each print transfer from the reference
argument types and the member request. The same host input
must drive the decoders and the same precondition must apply to both
premises and the conclusion. An extra premise or a change to their
order invalidates the reported contract. Lean checks the order, arguments
and multiplicity of the supplied calls. Source names remain
compiler-supplied labels. The target still owes both premises.

The structural projection, command, outcome and conditional print
transfer are model proofs. The inventory reserves those names even
if an optional projection row or field was omitted. Linked evidence
requires a separate artifact proof. A claim ordinal in a linked root
name must agree with the ordinal on the binding. A command may cite
a model outcome as a reference while supplying its own proof of the
printed result.

Parsing, typing, resolution, mapping the checked declarations to the
request signatures and extracting their match arms and expressions
remain trusted. The structural equations still come from that same
extraction. Replaying the projection checks the translation from the
ordered operations to total functions, including the result on every
constructor. It cannot detect a front-end mistake common to both
representations.

`HaleIR.RefinesBy` relates two executions under one input predicate and
an explicit observation relation. It allows different representations of
the two outcomes. Composition requires a proof that the observations
compose. Two implementations satisfying common predicates can still
disagree on an outcome. A comparison of state, events or failures must
specify which observations matter and justify that comparison separately.

`HaleIR.SameResult` observes just the complete return on all inputs.
`ReturnsLike.member` provides this relation for a selected entry.
`HaleIR.SameWord` specializes it to words, as used by `Refines.sameWord`.
`ReturnsLike` checks the ordered group
against the reified entries for the structural fragment. To transport
an output proof, `PrintsWord.transfer` also requires a target execution
under its own explicit precondition, decoded stdout equal to the signed
decimal word followed by a newline, and a successful exit with status
zero. A failed or nonreturning command cannot count as success.

For eligible free functions in a word refinement, the application model
also retains a routine with saved locals, ordered calls, returns and
conditional exits. Each write introduces a fresh slot. A direct call
needs one typed target and all its positional arguments. Its callee
executes on those arguments before the continuation observes the
reply. This fragment covers acyclic call graphs and branches where
both paths yield a result. General joins and loops may retain only
their separate expression-level guarantees.

For a qualified direct call, both the word evaluator and structural
equation reader require the complete import path, including the
alias in its declaring seed. The import table must resolve to
one canonical free declaration. Its numeric
declaration id must agree with the typechecker's unique answer at
the call site on the ordinary evaluation path. The sequenced program
checks that same identity for all recorded calls. A receiver, function
value, missing argument or ambiguous binding cannot select an
imported free body by its leaf name. The proof table carries the
resolved function index separately from any display spelling.

Structural projection still checks the callee's parameter and result
families, explicit arguments, admissible body and recursive descent.
The two list types in `tests/lean/verification/stored_writer.hl` have
distinct identities. The adapter preserves complete words. Only the
stored writer selects the low byte. The checked comparisons cover
the imported writer's exact frame, its body and trailer for arbitrary
initial sums, a changed checksum bit, and the mixed reader's header,
compressed bytes, checksum and advertised window. The separate
`stored_sequence.hl` proof above checks consumption of those blocks.
The imported call identity here is a source-level check.

A checked stack of effect prohibitions on an `Int` function is
transparent to word evaluation and sequenced call projection.
This includes `@deterministic`, `@no_syscall`, `@no_block`, `@no_ffi`,
`@no_publish`, `@no_spawn`, `@no_recursion` and `@effects(none: {...})`.
The effect checker still checks the call graph. The evaluator gains
no premises from these assertions and still requires a body for
every call. Other decorators in the stack keep the call outside
these projections.

`HaleIR.Program.correct` proves by induction that substituting bindings
and call arguments preserves execution. `HaleIR.Projects` checks the
function identity and agreement with a separately projected expression.
When both routines qualify, `HaleIR.Projects.transfer` compares their
executions using the proven result equality. The routines and all
available projection theorems are explicit conjuncts of the claim.
Parsing, typing, the mapping to resolved IDs and extraction of the
sequenced program remain trusted. The checked substitution step makes
no assertion about target effects, allocation or finite stack depth.

`lean/Verification/Resolution.lean` checks bindings independently
of the return projection. The `declarations` table is local
to a claim. It maps each distinct function index to its arity and
ordered program. `Program.Resolved` checks the binding at every call
in that program, including nested calls, calls whose return is ignored,
and both branches. A changed target can leave the projected value
unchanged while invalidating that evidence.

`substitution_<id>` proves that replacing calls to a resolved dependency
preserves the caller's projection whenever the replacement returns the
same word for all arguments. `Program.redirect` traverses saved locals,
branches, callees and continuations. A matching call keeps its argument
expressions and uses the supplied replacement as a whole. The proof
uses `Program.run` on both programs. It does not infer equivalence from
common postconditions. For each executed comparison, `replaces_<id>`
checks the member and reference declarations and applies the
substitution theorem to the actual execution equality. Its `inCaller`
field specializes this guarantee to any certified caller in the table.

When the lower derivation fits its budget, `calls_<id>` also checks
that every sequenced call has the exact owner and callee in
`lower.callSites` and a direct call edge in `full`. A carried dispatch
edge alone is insufficient. The proof covers all arms, retains the
outer owner for continuations and changes owner inside a callee. It
derives the corresponding call steps in the stated model and in every
model checked against these lower rows. These tables are sets of
resolved pairs. They do not distinguish two sites with the same pair
or establish argument order. The separate routine projection checks
the latter. An unavailable pair blocks this additional evidence for
that caller and its users. An absent or skipped derivation leaves the
pure substitution evidence intact.

`lean/Verification/Refinement.lean` gives the typed execution semantics
of the projected expression trees. The two sorts correspond to the
model's `Word` and `Condition`. A word argument is a position below the
common arity. Arithmetic wraps at 64 bits, comparisons use signed order,
and only a Boolean expression can select an arm. A counted addition
iterates the update from its initial accumulator for the nonnegative
part of the signed count. These expressions are pure and total.
The only observation here is the returned word. The claim says nothing
about intermediate writes, effects, execution cost or target code.

`HaleIR.checked` verifies the ordered list of implementation identities
against `model.groupFns` and requires agreement on every input of every
member. Both operand bodies are reified before the equality search's
normalization. Resolution of the reference and the projection of source
constructs into these terms, including local substitution, call expansion
and loop recognition, remain trusted. The package checks the reified
terms independently of the compiler's decision procedure.
`HaleIR.eval_subst` proves that substitution of pure arguments preserves
evaluation. `HaleIR.Refines.at_call` uses it to transfer agreement to
any such call of a selected member.

The value and control fragment admits monomorphic, non-fallible free
functions with explicit `Int` arguments and `Int` return. The compiler
symbolically executes bindings, local arithmetic assignments, branches
and calls with checked bodies on an acyclic call path. A counted range
with nonnegative literal endpoints admits up to 256 iterations of local
assignments. Each iteration sees the preceding updates. A branch with
only local assignments in its arms gets a conditional value for each
changed local at the shared continuation. If substitution closes the
test over constants, both arms must still project before the evaluator
retains the selected state. Ordinary case splitting follows a nested
decision shared with a result arm. For word contracts, `--lean-derive`
can also follow a separate decision that produced a compared operand.
A premise that decides the whole comparison takes priority.
Lean checks the resulting value law on its full word expression. A
bounded retry permits up to 18 case splits if the ordinary tactics
fail. Each path must return a word. The projection bounds depth at
128 and charges a 4096-node execution budget. External
calls, unknown targets, unsupported effects and budget exhaustion leave
the corresponding obligation open.

The compiler also recognizes a fold over `0..count` with a named upper
bound and a single `total += rate` assignment, or a direct tail call
with an exit returning the accumulator when the counter is nonpositive.
The recursive step decrements the counter by one, adds the increment to
the accumulator and passes all other arguments unchanged. The increment
cannot depend on the changing accumulator or iteration variable. The
range upper bound is evaluated on entry. Lean proves by induction on
the natural iteration count that the result is the initial value plus
`choose(count > 0, count * rate, 0)` in wrapping arithmetic. The signed
count gives fewer than 2⁶³ iterations. This establishes no timing bound
for the executable. Finite stack and allocation limits remain external.

A word may contain inputs, literals, unary negation, addition, subtraction
and multiplication modulo 2⁶⁴. `choose(P, x, y)` selects a word by a
Boolean formula. Formulas contain Boolean literals, signed comparisons,
`!`, `&&`, `||` and `implies(P, Q)`. A prefix of at most 32 nested
`forall(x, P)` introduces fresh universally quantified words. `result`
is the return value. `old(x)` is the value of the input at entry or a
field just before the update in `preserves`. Invariants only name the
current state. Group members must bind every name with the right sort.

Bitwise `&`, `|`, `^` and `~` operate on all 64 bits. Both `<<` and
`>>` fill with zero. The count must project to a constant between
zero and 63. A body with an unsupported shift leaves its consumers
open. The verifier never reduces a shift count modulo the word size.

For an equality of bit expressions with at most 512 nodes across
both operands, the compiler traces each output bit to a Boolean
expression on indexed input bits. It simplifies constant inputs to
gates and cancels equal inputs to exclusive-or. Identical routes at
all positions suffice for equality. Unequal routes alone cannot
refute it. A counterexample still needs an actual input assignment.
`HaleIR.Bits.checked` proves the route semantics from `HaleIR.eval`
and checks every position by kernel reduction. This proof does not
depend on a native computation oracle. The source projection, including
the width of each operand, remains trusted.

An equality can also factor both operands through one common subterm
`source & mask`, where the mask is a nonnegative literal. Replacing
every copy of that subterm, including occurrences in guards, must
leave no free inputs besides the replacement variable. The source
itself may depend on several words. `HaleIR.Bits.masked` uses the
typed substitution theorem and the upper bound on bitwise AND.
The kernel compares the two residual expressions on **every** word
from zero through the mask, inclusive. This is sufficient even if
some words in that interval cannot occur. A disagreement refutes a
claim only with a concrete assignment that fails the original goal.

Search considers at most eight candidate masks, at most 1024 values
per table and 524288 node visits charged by the sizes of both
residual terms per row. Refusing an oversized table consumes no
rows of that table. An exhausted search records the limit if the
other rules also fail. The bounds limit discovery only. They impose
no restriction on the original inputs.

The checker splits on tests and uses equality of affine expressions over
the word ring and implications between signed comparisons on a path.
It also closes a matrix of possible signed orderings over at most 24
terms by intersection and composition until stable, and propagates
non-wrapping signed integer intervals across equalities, inequalities,
endpoint disequalities and constant additions or subtractions (`x ± k`)
only after checking that `lo <= hi` and neither shifted endpoint wraps
64-bit signed arithmetic. Only established
equalities allow substitution into a polynomial over wrapping words.
The polynomial pass bounds degree at 16, live monomials at 128 and work
at 4096 units. It never assumes addition or multiplication preserves
signed order across overflow. Exhaustion leaves this rule inconclusive.
Zero and unit vectors distinguish unequal affine forms. Testing inputs,
including signed extremes, can refute other universal statements.
No finite sample proves one. Lean receives the original conditional
expressions, signed `BitVec.toInt` comparisons and explicit binders.

A closed conjunction of signed inequalities can also use inclusive
integer intervals. This search uses at most 512 nodes of the substituted
goal. The checker takes a nonnegative literal mask as an upper bound,
computes sums and differences, and checks all four corners of each
product. Every arithmetic bound must fit signed 64-bit words. A mask
observes only the selected bits of its operand, which can itself wrap.

To bound a difference more tightly, the checker can pair sums or
differences, factor out an identical multiplicand on either side,
and cancel identical terms. For masks of the same word, a subset of
the original mask loses exactly the bits in the set difference.
For masks retaining the sign bit, the complement bounds the nonnegative
discarded part. A bound on the original word then gives a signed bound
on the kept part. In a comparison `x - (y & mask)` the compiler can add
that discarded part to a separately checked bound on `x - y`. For
`y = x + bias` the difference before masking is the negated bias.
The bias itself can depend on other inputs. A power-of-two step and a
half-step positive bias thus describe nearest rounding with ties toward
positive infinity. The general rules also support nonadjacent bits.

These are word identities. Before using the tighter bound the checker
also establishes that subtracting the two independently bounded
results cannot wrap. The generated `signed_C_M_D` lemma for a tightened
top-level difference states the integer bound and equality of the
integer difference to the interpreted word subtraction. Its indices
identify the claim ordinal, member position and distinct difference.
Each `HaleIR.Range` application checks the original operands. The interval
calculation and the choice of cancellation steps need no trust.
Failure to find such a derivation gives no evidence against the claim.

A result-only `ensures` contract may also select a function with
one or more fixed `[Int; N]` inputs and optional scalar `Int` arguments.
Extents must be integer literals. This projection admits statically
resolved calls with explicit arguments, direct array parameter forwarding,
immutable reads, local integer updates and finite literal ranges under
the existing expansion budget. A subscript must be closed after local
substitution and range expansion. Dynamic subscripts, branching access
paths, opaque callees and unsupported operations leave the dependent
computation open.

The model's `Buffer` records each parameter's extent or scalar kind,
the positional input slots, each projected load, and the
returned typed expression over the slots. Repeated reads of the same
parameter and element share one slot. Every subscript keeps its closed
word expression, including those of unused reads. `HaleIR.Buffer.loaded`
checks that its interpreted signed value is nonnegative and strictly
within the declared extent and that the chosen slot denotes that
parameter and index. `Bounded` covers every one of the eight byte offsets
within the array. A literal range records loads after expansion. A
count-independent rate in a symbolic repeated addition uses its fixed
read footprint once, even when the dynamic count is zero. No read
multiplicity or timing claim follows. `HaleIR.Buffer.Ensures` states the result contract
and unchanged memory for every read-only invocation. The generated
proof specializes a universal word theorem to values supplied by the
buffer view. It allows overlapping read-only arrays.

For each projected array function F in a selected group,
`MANIFEST.json.buffers` records its signature, footprint, number of
loads, `bounds_F` root, and the assumptions for its ownership conclusion.
The fixed-array access proof remains available independently of a
failed result bound. Ingestion checks these roots separately from
claim ordinals. Logical bounds require no runtime contract. Ownership
requires a layout for every declared word, using `WordAt` in the
current arena generation, and permission for the caller, including
a loan if the holder is foreign. The theorem derives per-byte
reachability and liveness and identifies the owner for private storage.
The extraction of the signature and expressions from checked syntax
remains trusted. Read-only proofs also trust call substitution and
range expansion. The runtime must bind the views, byte decoder and
permissions to actual allocations.

A fixed-array function may assign with `=` to distinct elements of
one array parameter. Each subscript must be closed after substituting
actual arguments and literal range indices. The destination parameter
must be unread before the first write. Later array reads must use that
parameter at a previously written subscript. Every right-hand side
must depend only on pre-state slots. These restrictions avoid treating
potentially aliased views as distinct. Repeated destinations, stores
in an input-dependent loop and dependencies on a prior write require
further evidence and leave the corresponding contract open. Local
copies and output aliases are never silently substituted for the
caller's array.

The application model records an `Assignment` with its parameter,
ordered list of stores and raw return expression. Each store has a
subscript expression, value over pre-state slots, subsequent read
indices and one extra post-state slot. For a single store the Lean
transition `Assignment.run` writes eight bytes into
the supplied memory and decodes that word from the resulting memory.
`store_F` checks the slot, every later read index, and the equality
of the interpreted return with the expression used for result
reasoning. The proof of `Assignment.Safe` covers byte bounds without
premises. For any view with a round-trip word codec it gives the
written value and confines changes to the specified eight bytes.
Given layout, exclusive permission on the destination and separation
from the input allocations, it derives ownership and preservation of
all input bytes. Aliased arrays retain the byte write bound and
result even when the separation premise is unavailable. These
conditions and the independent store root are recorded in
`buffers[].store`. The byte codec, layout and projection of the
source actions still need binding to the actual implementation.

For this fragment `bytes_F` specializes the same transition to the
little-endian `HaleMemory` used by linked implementations. Its exact
premise is `base.toNat + 8 * N ≤ 2^64` for every declared array,
including the destination. It derives the shared `readLE` value for
each input slot, the `replace` update with the assigned word's
`octets`, the subsequent `readLE` of that value and preservation
outside the destination span. This theorem constructs the codec and
requires no user-supplied byte conversion axiom. It uses natural
addresses in the target heap and proves agreement with the modular
application addresses under that extent premise. A concrete target
may need a tighter address limit, allocation facts and code evidence.

For a writing function the optional `execution_F` theorem relates an
ordered source routine to this projected transition. The compiler
retains local bindings, original scalar arguments, resolved calls,
subscript expressions and array actions before substituting into
the result. Array parameters of callees identify their entry
parameter positions. `HaleIR.Buffer.Source.execute` evaluates each
index in its current frame, checks bounds, reads or updates the
current byte memory and passes that memory across calls. Literal ranges
retain their endpoints and inclusion flag. The interpreter supplies the
indices in order and requires exhaustion before continuing. Pure tails
use `HaleIR.Program`. The shared `RefinesBy` relation compares the
whole return and post-state pair for every view, round-trip codec and
input memory, including the possibility of a failed access. It also
specializes to the same `HaleMemory` observation as `bytes_F`.

An intermediate load may read a word already assigned in the same
output before later stores to distinct words. The compiler uses
`Scatter.written` for both the prefix ending at the load and the
whole list of stores. The two observations agree because the stores
are pairwise disjoint. Calls share the prefix count. When a destination
is observed at a single prefix, `Scatter.atReads` can select that
prefix per word and check the ordered execution once. The prefix must
include the word's own store. For different observation times of the
same word, `Scatter.readbacks` substitutes each individual load. Both
proofs check the return and final memory, including failed accesses.
This rule requires all store values to depend only on inputs. It does not allow reading a future
destination, overwriting a word, or assuming another array is disjoint.

The `buffers[].execution` row records a separate proof or an open
projection. An unavailable callee, an input-dependent range, or more
than 128 ordered operations leaves this extra projection open.
Independent arithmetic and footprint proofs remain available.
An array function that these projections refuse can have an ordered
routine of its own, described next. Selecting the checked declarations,
resolving parameter ports and copying the loop body into the source
routine remain trusted. The proof checks evaluation of those steps and calls,
including argument substitution, against the actual projected values
and effects.

#### Branches, readback and overlap in one array

A function that branches around its array accesses, stores what it has
read back, or uses a subscript that depends on the input has no single
substituted buffer. Its steps are recorded in order instead, as another
`source_F`. An `if` forks the routine: an arm carries its own steps and
everything that follows it. The right operand of `&&` and `||` belongs
to the path that evaluates it, so a read behind a guard is made only
where the guard holds.

`returns_F` states that this routine has a result for every memory,
every scalar argument and every address of each array. The routine
fails at an access outside its array, so the theorem gives the bounds
of every access on every path that some input takes. A subscript is
shown to be inside by the comparisons of its path with literals, for a
word plus a constant, a constant minus a word, or a word under a
literal mask. Two's complement wrapping is included: `i < 4` alone does
not bound a signed `i`.
The words of all steps, written out over the inputs, may have at most
16,384 operations and leaves between them. A word that is doubled in a
loop reaches that after eleven rounds, and the routine is then refused.

A selected function's routine is certified under `terminates`, and the
certificate is refused as `uncertified` when a subscript is not shown
to be in bounds. `array_routines[]` in the manifest lists each routine
with its array `widths`, its `status` and the premise `live_layout`. More
than 128 recorded operations have no routine. The operations count
once for each path that contains them.

A loop is recorded round by round. A branch in a round goes on to the
next round, or leaves by a `return`. A range may end at a value from
the input when it starts at a literal. Each round is then preceded by a
test of that end, which is evaluated once, and no array has room for
more rounds than its width, so the certificate needs a comparison that
keeps the end within some array. The proof covers every length that
comparison admits, zero and negative ones included.

Two comparisons of the same two words exclude each other's paths, and
so do comparisons of one word with literals. A value that the
comparisons of a path leave no choice for counts as that value.

An entry that calls a function without a role here is `open` with the
reason. A compiler makes calls of `memset` and `memcpy` of some loops,
and their entries are among these, also where the call goes through a
register or a word in memory. `returns_F` does not depend on it.

#### Calls in ordered routines

With `--lean-derive`, `buffers[].execution.calls` can name an additional
`buffer_calls_F` theorem for a writing function with calls. It includes
`execution_F` and checks a separate ordered list of caller and callee
IDs against `source_F`. A call enters the selected function for its
body and resumes in its original caller. Repeated calls, discarded
results and calls in pure suffixes retain their positions. Pure
suffixes use the same `Program.Calls` predicate as scalar routines.
Every pair must occur in the direct typed sites and the full model
edges. Lean derives a call step on that model and on every model
successfully derived from those lower rows.

The list is a traversal of the supplied code, independent of the
return and memory observation. The compiler still resolves each source
occurrence to a declaration, specializes its array ports and supplies
the callee body. The lower rows establish membership of the direct
pair and do not encode occurrence order. Ingestion checks the root's
dependency on the same ordered execution. It gives this theorem no
additional model claim or linked credit. A missing direct pair leaves
the call binding open. A skipped or disabled derivation omits it.
In both cases the other buffer guarantees remain available.

With multiple stores, `HaleIR.Buffer.Scatter.Program` commits each
word in source order. The proof checks the modular distances between
word offsets in both directions, so even wraparound overlap is
excluded. Each pair consumes a unit of projection work. Every read
of an assigned value must select its own post-state slot. Distinctness
ensures the value survives all later writes. The generated `store_F`
proves all word bounds and the return expression over the final
memory. The corresponding `bytes_F` proves the shared sequence of
`HaleMemory.replace` updates, every decoded word and equality of
pre- and post-state bytes outside the union of the spans, including
gaps between words. These symbols are local to the function.
`buffers[].store.words` lists slot numbers in write order along with
the actual array indices and read counts.

When a proved array contract uses an exact signed comparison of the
entire returned difference, `transfer_C_M` exposes the two operands as
`HaleIR.Expr` terms over the same input slots. It proves their signed
integer difference lies in the discovered inclusive interval. This
theorem cannot be obtained from two separate claims about the outputs.
A difference nested in another expression is insufficient to bound
the whole return value.

`HaleIR.Buffer.Transfer` gives two independent composition rules.
For a returned word, a signed interval on the right operand minus the
reported result adds to the source interval on left minus right.
A failed outcome has a reason and gives no numeric guarantee.
For a call with a byte write footprint excluding the input allocations,
the layout establishes preservation of all declared input bytes and
equality of the input environments even on failure. Scratch and output
bytes may have changed. The preservation rule needs no value contract.
Even after a failed call, rerunning the right operand in post-call memory
returns a value within the original interval relative to the pre-call
reference. This fallback theorem requires only layout and preservation.
The value rule needs no write permission. `Store` discharges the frame
premise for a single word destination with a valid output index, a
private live slot, an allocation distinct from each input, permission
and a write bound on its eight bytes. The host must identify any
externally returned result with its actual observation, such as
`Output.word` decoded after the call.

`MANIFEST.json.external_transfers` records the source interval,
the conditional result and preservation assumptions and the absence
of a failure value guarantee. The optional single-word frame rule
lists its own placement, permission, separation and write premises.
Ingestion audits the roots without crediting an external implementation
or target binding. For a writing function, the right operand must
also equal the actual expression stored. The generated
`Assignment.Transfer` relates the pre-state reference to the decoded
post-state word. Under the external frame contract it covers the word
rewritten by the source after a failure. The codec assumption for
these observations is separate from the external result and
preservation assumptions. The manifest keeps the pure recomputation
in `fallback` and its decoded store in `written.fallback`, so an
unknown codec leaves the pure guarantee available.

For an assigned comparison, `transfer_C_M` proves
`HaleIR.Buffer.LittleEndian.Transfer`. Its `source` field contains
the abstract computation and external contracts. Its `projection`
field relates each pre-state load, including repeats, to the exact
`readLE` used at the evaluated source subscript, and the store to
the updated heap. Its `outcome` field proves the actual return is
the reference minus the decoded post-state destination word and
bounds that signed mathematical difference. It derives the owner
and input frame for a valid placement. The external result rule
uses that decoded word. If the device fails, a valid input layout
and the write contract suffice to bound the word observed after
rerunning the source.
These little-endian observations all require the extent premise
stated above. The manifest lists the additional ownership and
fallback premises separately in the transfer's `little_endian` row.

For multiple stores the compiler checks each explicit difference between
a pre-state expression and a post-state word in the return expression.
A component report names one reference per written slot.
`HaleIR.Buffer.Scatter.Transfer.declared` checks that the projected return
expression contains a comparison for every reported slot and that all
its comparisons use structurally identical pre-state references. This
includes comparisons inside guards and zero-weight terms, even if their
own bounds could not be proved. Conflicting references leave just that
slot unresolved. Other components and scalar claims remain independent.
If a development package predates the `Transfer.declared` check,
regenerate its scatter proofs before auditing component coverage.
Each reported comparison also needs a signed error proof for that same
reference and assigned value. No component interval follows from an aggregate
bound alone. A `HaleIR.Buffer.Scatter.Transfer` root proves the
component intervals against decoded words of the same final heap.
Its `device` rule substitutes one external call, with one optional
failure reason and one post-call heap. On success it reads each
reported destination from that heap and adds the device's own signed
error interval for that word. Failure carries no error guarantee.
Preservation and source fallback still require an input layout and
a frame. The source's `externalFrame` rule can discharge the latter
for a private, separate output under the placement premises if all
external writes stay within the destination spans. It works on partial
writes and failure too.

For a scatter, `Program.iterate` applies the same source update to the
previous byte heap any finite number of times. With the same view,
`Projected.repeatFrame` preserves every byte outside the written spans
for all iteration counts. This conclusion needs no placement premise.
`Projected.repeatInputs` also preserves the complete input bytes and
the values used by the computation under the extent and placement
premises. `Transfer.repeated` then identifies every reported word on the
next call with its first value and checks its error against the original
reference. These statements concern calls with the same scalar inputs
and no intervening transitions. Repeated *external* calls still need
the device and frame contracts on each invocation.

If the ordered execution and component transfer are both available,
`trajectory_F` composes them. Its `observe` field runs the actual
`Source.Routine` on the memory returned by every previous invocation.
After any number of prior calls it proves the next return, updated heap
and unchanged bytes outside the writes. For each reported component it
also proves the decoded value and signed error under the placement
premises. The optional `trajectory` entry in the transfer names this
theorem and the ordered execution root. Ingestion checks their function
indices and includes both bodies. An open execution removes this joint
root while leaving independent component and frame proofs intact.

The `transfer_buffer_F` root is attached to the function. It remains
available if an aggregate return contract is unresolved or refuted.
It carries `origin: "buffer"` and has no claim ordinal. A transfer
with `scope: "written_components"` lists each proved
`slot`, destination `index` and signed `error` in `components`.
`complete` is checked against the ordered list of all written slots.
Any missing slots appear in `unresolved_slots`. This measures coverage
of the writes, independent of the aggregate claim and excluding gaps.
If there are no such proofs the package omits that transfer. Ingestion
checks that the observations and missing slots partition the listed
writes. Before reporting coverage, ingestion imports the built package
and checks the type of the transfer and any attached trajectory against
the actual observation list and completeness bit. Kernel reduction
compares the argument widths, input slots, load count, destination port,
ordered indices, readback counts and each signed interval endpoint.
Changing both manifest tables cannot substitute a different destination.

For scalar transfers, the reader recovers the operands from the proved
computation or the assignment’s expanded return value. It checks the
interval against the transfer theorem and compares direct declaration
identities so equal buffer shapes cannot stand in for one another.
The report and reader share the same conditional requirements for the
codec, layout, ownership, external calls and fallback. Dropping a frame
premise or changing a conditional status stops coverage generation.
The binding of an external device to its post-call heap and source
extraction still need separate evidence.

**Status-returning device calls and local recovery**

For example, in `tests/lean/verification/accelerated_layer.hl`, a C
function receives an opaque handle and three packed scalar words. A
nonzero reply runs the ordinary rounded layer on the heap left by the
device. The caller returns the original status in either case. The C
ABI for this path uses `Int` arguments and result. The fixed arrays
stay in Hale.

With `--lean-derive`, an optional `dispatches` array under a component
transfer records each such caller. The compiler projects a call binding,
a guard comparing the reply with a literal success status, one local
fallback on inequality, and the returned reply. The fallback receives
the unchanged parameter prefix, and the remaining scalar parameter is
the first C argument. The other arguments are exactly the fallback's
ordered input footprint. The compiler checks scalar and indexed reads,
argument widths and both resolved declarations, including imports.
A different protocol or missing call binding leaves the ordinary
execution and component proofs available.

`dispatch_O_E_F` ties the caller O to the distinct external E and local
fallback F, the typed call edges and the fallback's ordered trajectory.
The `HaleIR.Buffer.Scatter.Dispatched` theorem uses a host relation
indexed by the selected function, actual words, initial heap, status
and resulting heap. It preserves separate conclusions.

- For any observed call and fitting array extents, execution returns
  the observed status and exactly the device heap on success or the
  fallback update of that heap on failure.
- On success, each decoded result differs from the reference by the
  sum of the certified local interval and the assumed device error
  interval relative to the local word. A status alone gives no bound.
- If the host writes only the listed output words on every outcome,
  the final heap preserves bytes outside these words. With layout,
  live private output and separate input allocations this also gives
  input preservation and ownership. On failure the same premises
  recover the original local error bounds even after a partial write.
  No accuracy contract for the failed computation is needed.
- The `repeated` field covers any finite sequence of actual dispatch
  executions with the same scalar inputs, handle and buffer bases.
  Success and failure can alternate. The frame contract must hold at
  every reachable heap. This preserves the bytes outside the written
  words throughout the sequence. Under the placement premises each
  call still reads the original input words, so subsequent comparisons
  use the initial reference. Each successful device result still needs
  its own error contract.

Ingestion checks the immediate trajectory and execution dependencies
and compares the dispatch, ordered reads, extents and success status to
the imported theorem. The model assumes no termination of the host
call. Source extraction, linking the selected C implementation, mapping
the handle to the right allocation and relating its actual status and
heap to the host contract remain external obligations. The conditional
root contributes no additional model claim or linked evidence.

**Extended signed interval rules, memory-mapped weights and two-stage buffer pipelines**

The signed word interval calculus (`HaleIR.Range`) extends correlated
difference and range derivations across:

- signed negation (`neg`, `byNeg`), left shifts (`shl`), and nonnegative
  logical right-shift scaling and quotient error (`shr`, `shrDiff`, used
  for offset-binary round-to-nearest fixed-point downscaling);
- dual-quantized bilinear product differences (`byBilinear` and
  `byBilinearAlt`), choosing the tighter safe decomposition when both
  operands carry approximation error;
- additive/subtractive offset composition (`byAddRight`, `bySubRight`,
  `byAddLeft`, `bySubLeft`) and reflected `BitVec 64` commutative-ring
  reassociation/cancellation (`HaleIR.Algebra.eq_of_norm` with
  `HaleIR.Range.byEqual`) inside `exactDelta`;
- guard-refined conditional branches (`choose`, `chooseWith`, `refine*`)
  and compositional saturation/ReLU trees (`IsClamp`, `clampBounds`,
  `clampBothDiff`, `clampRightDiff`, `clampLeftDiff`), accounting
  explicitly for clipping whenever the reference range exceeds the clamp
  window.

When a written transfer has read-only array input ports distinct from
the output port, `MANIFEST.json.mapped_weights` records
`mapped_transfer_*` (`HaleIR.Buffer.Mapped.WordTransfer` or
`ScatterTransfer`) and, when dispatches are present, `mapped_dispatch_*`
(`dispatchedMapped`). `Mapped.Placement` requires arena ownership and
privacy only on the output port and unmapped arena input ports, while
requiring `Fits` and byte-span disjointness from the output span on
read-only memory-mapped weight ports.

For a sequential two-stage routine executing Stage 1 into intermediate
array port `mid_port` and Stage 2 from `mid_port` (and outer read-only
ports) into `out_port ≠ mid_port`, `MANIFEST.json.buffer_pipelines`
records `pipeline_P` (`HaleIR.Buffer.Pipeline.Composed`) when both
underlying stage buffer programs are selected. There is no model or
linked claim credit: an ordinary `require ensures` claim over a wrapper
whose Stage 2 reads another array parameter after Stage 1's store
remains open because callers may alias array arguments. Under explicit
`Fits` and `Separated` (disjointness of Stage 2's non-`mid_port` ports
from `mid_port`), `pipeline_P` proves the two-stage byte frame, each
reported `end_to_end` error interval against pre-state two-stage
references, and Stage 2's unconditional `output_ranges` on an arbitrary
intermediate heap (`independentStage2`). When Stage 1 is a status-checked external
dispatch wrapper with `--lean-derive`, `pipeline_accel_P`
(`composeAcceleratedStage1`) preserves Stage 2's unconditional
saturation ranges and outer frame under Stage 1's write-frame contract
alone (without requiring a device accuracy premise), recovers the exact
two-stage full-precision error intervals on device failure, and composes
Stage-2 perturbation intervals on device success. `hale ingest-lean
--package` verifies every mapped-weight and pipeline root, stage link,
port list, and interval in the Lean kernel before reporting coverage.

For an uncertified proof claim, the diagnostic records the first
obligation that still blocks the proof. In bounded case search this is
the first failed leaf of the unsuccessful derivation, with assumptions
in the order they were added and their actual polarity. A failed attempt
to rule out a premise or a guard does not block a proof. Neither does a
failed alternative when a later alternative succeeds. Such attempts
still spend search steps. Signed comparisons of wrapping sums,
differences and products can remain unsupported after the order and
polynomial rules run. This is distinct from using all available steps.

`hale verify --json` includes a `proof` object on the corresponding
diagnostic. When emitting a Lean package the same object appears on the
claim's `not_emitted` row. Ingestion carries it into
`package.claim_rows` in `coverage.json`. Match `ordinal` within the
same claim table. Diagnostic data cannot supply a theorem or a binding.
The checker's `Refusal::report` takes the ordinal and goal from that
table and returns the same structure.

- `kind` distinguishes `unsupported`, `exhausted` and `unresolved`.
  A refusal for an invalid or refuted claim instead reports `invalid`
  or `counterexample` through the API. The existing verdict remains
  authoritative.
- `obligation` is the open comparison or condition. When projection
  cannot supply one, the report identifies the operation or property
  that needs evidence. `assumptions` lists active local facts.
  Contract parameters and quantified binders retain their names.
  Other slots use positional names. `detail` gives the reason and
  `unsupported` names any identified unsupported reasoning steps.
- `budgets` describes bounded search work and encountered cutoffs.
  Each item has `name`, `configured`, `consumed`, `exhausted` and
  nullable `requested`. A refused request distinguishes exhaustion from
  successful use of the final unit. `proof_steps` counts recursive goal
  visits across the whole attempted search, including probes. Its limit
  is 1024. A structural bound reports the allowed size and the requested
  size. No search counter is inferred for an unsupported operation.

For structural refinement, report the attempted constructor equation
and its child hypotheses using the slots of the generalized lemma.
The report retains the first failed constructor when no specialized
lemma succeeds. A cutoff in a later attempted equation identifies that
equation. The normalization allowance is 131072 units per primary
equation. A failed multi-unit charge leaves the remaining units
unspent and reports the total requested. Projection depth, dependency
depth and count, reduction depth, context size and closure limits are
separate resources. Auxiliary probes that are discarded do not
contribute hypotheses or counters. A closed witness of disagreement
still takes priority over search diagnostics.

The control projection uses a maximum over both branches to witness
finite evaluation. Its abstract steps apply to the expanded expression.

The progress checker can also infer a ranking for a unary tail call or
a loop over an input copy. Every continuing step must subtract a positive
literal k from a counter at least k. The exit must return a literal or
the counter. The decreasing measure is the unsigned natural value of
the word. The signed guard ensures the subtraction cannot wrap. Lean
proves well-foundedness of this transition for every starting input.
The claim excludes finite stack, memory and wall-time limits.

For a non-expanded body the nonblocking checker projects a graph of
primitive local operations and explicit free-function calls. At each
read the checker requires a local binding in scope at that site. The
callee of a direct call needs a unique resolution to the declaration
being projected. Reading a global may evaluate its initializer, so an
unmodeled global read prevents closure even when a previous local has
the same spelling. Unsupported statements also prevent closure. Lean checks
that every address reachable by any sequence of calls denotes a known
nonblocking row. Recursive cycles are admissible here. They need a
separate termination argument. This check gives no progress result for
waiting threads, lock ordering or channel scheduling.

A method can be the subject of `ensures` and `refines`. The input
vector is the receiver fields in declaration order followed by the
explicit arguments in declaration order. A functional reference is
an ordinary free function over this vector. For each member the checker
compares its return on every such input against the reference result.
There is no implicit assumption that a receiver invariant holds.

In a method postcondition, an unqualified field denotes its final
value and `old(field)` the value at entry. Arguments keep their entry
values. `result` denotes the returned word and is unavailable on a unit
method. Field, argument and quantified names must be unambiguous. The
checker uses the complete method step shared with retry checking.
For a unit method on a projected state machine, it uses the composed
update from entry through the final statement. This lets the claim
observe the live prefix of a bounded list. The machine still checks
receiver invariants at every individual write. List validity is a
separately proved premise of the postcondition.
No retry annotation or retry proof is needed for these claims.
A method with unsupported effects, an unprojected call or an unhandled
failure leaves dependent functional obligations open. Selection and
effect reachability still use the resolved method identity.
The projection from checked statements to symbolic updates is trusted.

For a total method returning a flat record, `result.field` names one
field of that record. A record with one field still requires the selector.
A scalar return comparison does not coerce a record. A request record
contributes its declared fields in order. The receiver fields of a
direct child occupy the child's position in the parent. Receiver
and request words are read from the same input in the comparison.

An ordinary wrapper may make one resolved, non-looping direct call
on itself or an owned child, including a seam after expansion. It may
compute the request from arguments and framed fields and transform
the returned word into an Int or a one-field record. The caller's
other storage is preserved. The call requires explicit Int parameters
and an Int reply. For a fallible callee, the caller must supply a
pure substitute reply on rejection as described below. An unmodeled
call, an unhandled failure exit or an unresolved implementation keeps
dependent comparisons open.

For projected frame and call subjects, a postcondition asserts the
existence of the actual invocation outcome and the condition on that
outcome. The checker derives an arithmetic witness by substitution.
The emitted proof applies `HaleIR.ReturnsStep` on the original frame or
the immediate callee, then checks that witness. The `method_projections`
inventory identifies each `method_behavior_<id>` root. Each composed
root includes the immediate edge from the derived graph or, without
derivation, the projected slice. Ingestion checks its immediate proof
dependency before folding imports.

The functional guarantee observes the result and specified state
fields on one successful invocation. Effect restrictions, failure
handling, repetition and linked correspondence require separate
evidence. A shared postcondition alone gives no replacement rule.
Extraction of the checked call, its frame and the typed expressions
remains trusted. The kernel checks execution of the emitted frame,
argument substitution, reply transformation and the observed result.

A signed state machine admits closed non-exported loci with one to 64
`Int` fields, closed defaults and constructor overrides, and ordinary
unit methods composed of assignments to `self.field`. A single assignment
may be guarded by an `if`. The false path either leaves the receiver
unchanged or assigns the same field in a single `else` assignment.
Each write represents a transition with arbitrary method inputs.

Every explicit constructor override is associated with the resolved
locus name, including a qualified path through an import. A local locus
of the same short name has its own set of initial states.

A direct child locus can contribute signed fields to this same
induction. For example, `probe.peak` names a child field and
`old(probe.peak)` its value before the current write. Every parent
default and override must create the child with a fresh literal and
closed inputs. A direct child may include flat records and bounded
lists. Their paths carry the child's name, and the list offsets move
with the child. The combined state fits the 64-slot bound. A reference, replacement,
unknown alias, deeper child, or unresolved call prevents this projection.

Each individual child write is a transition on the joint state,
framing the other fields. Induction includes every child method with
arbitrary inputs, even methods the parent never calls. This can leave
an invariant open if it needs a call-site precondition. The checker
also composes direct unit calls and acyclic same-receiver forwarding
in dependency order, including expanded seams. Each call captures its
arguments before applying the callee's sequential update. Immutable
bindings may depend on request words and pure calculations. Callees
must agree with the type checker's resolved call sites. State proofs
still quantify over individual writes. The receiver layout for a
linked proof needs separate child storage and dispatch evidence.

For an operation with a result or an explicit admission decision, the
projector captures each visible update from the method frame described
below. At a given write, each field already overwritten has a fresh input
for its original value. All other fields still have their entry values.
The write is enabled when the original inputs pass admission and the
preceding prefix produces the current receiver. Otherwise the observation
is unchanged. Thus local values survive writes, a rejection performs no
writes and every intermediate value is subject to induction. One list
operation is a single logical update. Its temporary slots are internal.
These transitions assume serialized execution with no intervening writer.

For a pure caller, the resolved call contributes the entire callee update
to the method outcome. Its child writes already occur in the joint
relation. The invariant proof must cover them even if no claim mentions
the method directly. The kernel checks the property by induction
over the supplied constructors and transitions. Enumeration of the visible
statement boundaries and lifting those transitions into the parent are
trusted extraction steps. An unsupported member prevents that whole
receiver induction. Independent method observations can still be proved.

A signed state can include initially empty `bounded[Int; N]` fields,
with capacities 1 through 16 and at most 64 slots overall. Each list
contributes the count and its indexed slots. The claim can observe
`items.count()` and `(items.at(i) or k)` for signed literals `i` and
`k`, including both under `old` in a two-state law. A read outside the
live prefix yields the fallback even when the inactive slot contains
a previous value. No law can observe that inactive value.

A push writes the next slot and increases the count in one transition
when space remains. A set replaces a live element. Both leave the whole
list unchanged on failure with `or discard`. A clear drops the count to
zero. Truncation clamps the new count between zero and the old count.
All arguments and fallback reads must be pure. The projection reads
resolved list intrinsics on the current receiver. It rejects overrides,
unknown aliases, outside mutation and unmodeled failure dispositions.
Physical layout, target bounds checks and atomicity during concurrent
access remain separate obligations.

A two-state claim quantifies over every input with counts in range,
including states no constructor reaches. The package separately proves
by induction that every constructor and write preserves that range.
All other words, including scalar copies of lengths, still range over
the full signed domain. The search uses capacity as a candidate bound
and only transports signed order through offsets after excluding
overflow at both endpoints. The package checks the original wrapping
word conditions.

A signed slot can also be one field of a value record. The path
`row.high` refers to the current component, and `old(row.high)` to
its value before a write in a two-state law. A quantified binder cannot
shadow the container. The type must resolve to a monomorphic top-level
record with only required `Int` fields. The locus default and every
override of the record must be closed literals supplying all fields.
Declaration order determines the slot positions, independently of the
order of initializers. Each leaf counts toward the same 64-slot limit.

The projection uses each full path to resolve reads and guarded or
unguarded writes, including the targets on both branches. It reuses
the state machine, induction and saturation rules below. The mapping
of source paths to positions is trusted. An assignment to the whole
record, a deeper path, an unknown layout or a possible outside write
leaves the machine unsupported. A record passed as a parameter can
alias its caller's storage. Until alias resolution can rule that out,
an indirect write to a matching leaf name blocks the projection even
if another record could be its actual target. The model assumes no
foreign mutation. No byte offsets or target layout follow from the
order of logical slots.

Adjacent read-only machine integers, Booleans and floats can occupy
other slots. Their initializers must be scalar literals. A direct
zero-argument accessor returning a single field has no state transition.
The signed relation cannot use these neighboring fields as inputs or
write them. The command projection retains their default bit patterns.

For each projected state machine, saturation starts with the signed
bounds between fields, zero and closed initial values that hold in every
initial vector. Each pass substitutes each write into each remaining
fact and drops facts whose postcondition cannot be proved from the
preceding set. A pass removing nothing certifies closure of the candidate
set under these checks. Up to 64 candidates are retained for analysis.
Exhausting the 16,384 transition checks discards the unfinished basis.
`MANIFEST.json` records the candidate counts, removals per round, stable
facts, limits and strengthened claim members under `saturation`. A fixed
point concerns this finite search domain only.

For a composed receiver selected by a proof claim's resolved group,
`--lean` and `--lean-derive` also emit `inferred_state_L`, where L is the
locus index. Selection includes a method's canonical owner. This proof
states the whole nonempty fixed point as one conjunction over reachable
states, even when the source requests only a method postcondition or
a separate preservation law. It uses the same constructor and write
obligations as an explicit invariant. Unsupported receivers, empty bases
and interrupted elimination passes have no such theorem. Independent
receivers and explicit claim judgments keep their own evidence.

The optional `saturation.states[].induction` entry gives the root, locus
index, positional field paths and `extracted_transition_table` boundary.
Its status `emitted` records a proof to replay. `inferred` alone describes
search results. Neither grants a claim verdict or linked coverage.
`--check-lean` compares the fresh source emission and checks the package.
`ingest-lean --package` audits this root separately from the authored
claim ordinals. Replay checks the initial vectors and each write in
the stated table. Source extraction of these vectors, visible write
prefixes, guards and child offsets remains trusted. In particular the
table is extracted separately from the executable method frames. Their
projection theorems do not prove that this table captures every possible
source transition. The result assumes serialized calls and no outside
mutation, and supplies no storage or runtime contract.

For a direct owned-child call into a scalar method frame, the optional
`induction.prefixes` entries give a stronger connection to execution.
They identify the caller, callee and child slot offset, and list a
zero-based transition index for each frame instruction. A private local
has a null index and must leave the observed receiver unchanged. The
compiler matches the resolved callee to candidate rows, supplies the
original request and earlier field values as witnesses, and emits
three separately auditable results for caller F.

* `frame_checked_F` proves `HaleIR.IndexedFrame` for every initial
  receiver and child request. It contains `HaleIR.Covers` and the exact
  transition indices. Each observed store must equal the nominated
  update on the previous observation. In addition to closure under the
  complete table, each update must preserve any predicate closed under
  its selected rule alone. Private steps must be identities. The observation
  keeps all outer fields and checks admission on the entry state.
  Rejection observes the unchanged parent at every prefix.
* `frame_prefix_F` applies `Covers.prefix` to an arbitrary instruction
  count. Every prefix reached from a reachable state is reachable.
* `frame_result_F` instantiates the actual request adapter, checks the
  full child frame against the direct invocation's final receiver, and
  applies the inferred bounds to that receiver. The caller's existing
  method proof still checks the full result and call edge separately.

For example, `lease.hl` matches a saved local and three stores in
`Vault::reserve` under `Kiosk::open` to the identity and writes 5–7 of
the eight-write receiver table. The prefix proof covers that call.
Other table entries, extraction of the typed frame and constructor
vectors, and the source ownership model remain trusted. A mismatch in
the number of entry witnesses omits the prefix transfer. The induction
over the extracted table and method proofs remain separately available.

For a bounded child, `method_projections[].list_writes` records half-open
ranges of frame instructions, indexed from zero, and `instruction_count`
gives the frame length. The caller's `induction.prefixes` row repeats the
ranges. Each list operation saves the new words in private frame slots,
then installs those words in the list. Only the last install has a
transition index in `write_rows`. A null index inside a range marks a
private intermediate instruction. The logical receiver at that point is
the last completed state, even if a physical slot has already changed.

`HaleIR.Batches` checks the entire ordered frame against that partition.
A single instruction may update a scalar or local outside the list
intervals. A list operation must save and install all elements of one
list in order, optionally including its count. Every install must read
its corresponding saved word. Each completed operation is checked
against a lifted table transition, including all outer fields and
the entry guard. `frame_prefix_F` uses `HaleIR.committed` to count the
instructions through the last completed operation at an arbitrary
instruction prefix. It also proves `HaleIR.PrivateChange`. Even at an
intermediate instruction, the actual frame agrees with that public
prefix on every scalar, request word and element of every other list.
`Batches.complete` checks that the full frame ends on such a boundary,
so `frame_result_F` observes the actual final state.

During package ingestion the compiler reconstructs the entire sequence
of batch lengths from those half-open ranges, including single steps
between the list operations. Lean compares that sequence for every
receiver and input with `frame_steps_F` in the imported proof. It checks
the instruction count, layout and selected callee against the
`frame_checked_F` witness. Every prefix must match the imported
witness. Without list ranges, Lean requires `HaleIR.Covers` for the
same receiver, input, steps and callee. The importer also checks the
receiver and argument widths against the callee and compares each
reported commit position with the destination of the last instruction
at that boundary. Lean checks the number of writes and matches the
ordered indices against the imported theorem type. Each completed
batch contributes one index. A private step contributes `none`.
Replacing rows 5–7 with 0–2 in `lease.hl` fails even though the commit
positions and lengths stay the same. Deleting the list inventory,
moving an installation into the saves or reporting a local write as
a scalar commit also fails before coverage is reported.

For example, `catalog.hl` projects `Sensor::replace` through
`Gauge::apply` and checks each clear and push. In `reservations.hl`
a rejected fill leaves the entire parent state unchanged. This rule
assumes exclusive serialized access, with no observation, callback or
failure between a list operation's internal instructions. Extraction of
the source operation boundaries and list layout is trusted. The result
concerns logical storage and establishes neither native offsets nor
persistence.

**Callers and rejection outcomes.** After checking a direct child
frame, the compiler may also emit `induction.transfers`. A transfer
identifies the calling function F, the resolved site ordinal I within
that function, and the direct target T. It records its immediate
prerequisite in `prior`. The first step uses `frame_result_F`. Each
successive step consumes the preceding transfer at the request
computed by its own adapter. Caller and callee must have the same
receiver and list layout at each such step. These adapters may bind
pure locals or transform the reply. Each must make exactly one
direct, non-looping call and leave the receiver to that callee.

`frame_transfer_F_I_T` checks the site triple against the caller's
projected call table and checks the complete invocation against its
method result. With `--lean-derive` it also checks the typed endpoint
pair in `lower.callSites`. The source ordinal comes from the model's
call relation. Extracting that relation remains trusted.
`HaleIR.sameReceiver` transfers reachability and the inferred bounds
across an equality of receiver observations. It allows different
result types on the two sides. Each caller's own method proof still
checks its actual returned value.

For fallible leaves, `frame_rejection_F` evaluates the first matching
leaf guard on the original receiver and the successively adapted
request. Its ordered alternatives are recorded in `rejections`.
For every selected tag, the transfer proves membership in those
alternatives and an invocation returning the **unchanged complete
receiver** and the exact fallback, including every enclosing reply
transformation. `frame_recovery_F` retains that calculation even when
the public caller returns an ordinary record. For example,
`Kiosk::submit` in `lease.hl` reaches `Vault::reserve` through
`Kiosk::forward` and `Kiosk::open`. A full store and a negative
quantity can select different failures while producing the same
public ticket. Both alternatives preserve every field.

`ingest-lean` checks the site, immediate dependency, compatible layout
and ordered failure data for each row. It checks the prior result and
the caller's method proof in the term dependencies before folding
imports. A missing transfer leaves independently checked frame and
claim results available. These results concern serialized invocations
of projected methods. Durable storage, crash behavior, delivery and
visible external effects continue to require their own contracts.
An inferred bound gives no independent evidence of retry stability.

**Interleaved requests on independent receivers.** A transfer can also
carry `retry` when its own caller has a checked repetition law. Its
`frame_projection_F` bundles references to the invocation, method step,
reachability predicate, inferred bounds and ordered guard and fallback
adapters. The compiler generates `frame_retry_F` from that transfer,
`inferred_state_L`, the repetition law and `lost_retry_F`. The result
retains the complete outcome of each source invocation. A typed
rejection selects an actual alternative, leaves every field unchanged
and computes its fallback receipt. Repeating a request can change the
receipt even when the state is already stable.

The same root proves a possible three-attempt execution for any pair
of distinct keys and any two request values on independent receiver
instances. The first invocation executes and loses its acknowledgement.
An invocation at a second key returns its own receipt. The retry at the
first key answers from the first post-state. All three lists of selected
events remain in order. Both touched receivers end at their respective
single-step states. Every other receiver remains unchanged. The
single-receiver `LostRetry` component also permits a private journal
change. Executing a call and discarding its result in source does not
by itself establish an acknowledgement loss.

When the compiler can also compose a storage contract through the
actual call chain, `retry.session` names a separate conditional theorem,
`frame_session_F`. It consumes the same named store operation and
`Implements` and `ReportsWith` premises as `reports_F`, the checked
state and reply conversion in `retry_view_F`, and a routing contract
for the session. The key addresses a complete receiver. A field inside
one repository row or an unrelated correlation claim supplies no
evidence of independent routing. `Routes` requires the following facts.

* Each visible attempt runs the selected receiver's action at its actual
  input with its actual notice and complete ordered list of events.
* Every other key's observed receiver remains unchanged.
* Each private step omits the notice, emits nothing and preserves
  **every** key's observed receiver. Unobserved journals can change.

For every finite serialized history in one live session the result
preserves the global order of keys, inputs, notices, observations and
event lists in a single execution. `Session.record` can annotate every
visible attempt with the complete receiver map **after** that attempt.
`Session.states` preserves all those labels along the same abstract
execution, including on loss or refusal. A label is distinct from a
public event. Receipt encoding must be injective.
An application rejection, a refusal before execution, and a lost
acknowledgement remain distinct. Loss alone permits either execution
or a stop before execution. A reachable initial receiver stays
reachable and satisfies its bounds at the end. For any key whose
attempts all carry one identical input, restricting that same history
to the key yields the ordinary retry classification. An intervening
different input at that key removes the classification premise. The
global execution and reachability result still apply.

`parcel_slots.hl` runs a pair of receivers with an intervening pickup.
Sharing one locker under two addresses breaks the second receipt.
The theorem supplies no routing implementation, delivery progress,
restart guarantee or exactly-once publication law. In particular the
keyed worker's membership ledger and notice stream require their own
proof. A repetition proof specific to a restricted caller can yield
`frame_retry_F` without any storage theorem. `ingest-lean` audits both
roots independently and checks the immediate operation, loss, transfer,
state conversion and report dependencies before folding imports.

Each default vector and explicit constructor gives a base obligation.
Induction tries the requested property P alone first. When supporting
facts are needed, the compiler emits a joint invariant consisting of P
and the surviving bounds. Lean checks its initial states and closure
under all writes with arbitrary arguments and projects P on reachable
states. A linked proof repeats the induction over decoded commits. The
inferred facts are never added as axioms. Failure of the induction step
leaves the invariant uncertified since the prior state might be unreachable.
`preserves` requires at least one write and checks its
relation unconditionally. A possible outside field assignment, missing
constructor semantics or unsupported handler blocks the proof. These
rules assume serialized Hale state updates and no foreign mutation.

Temporal claims over the transition system retain their own fairness,
invariants and rankings.

`ClaimIr::Proof` carries the typed predicate and the resolved references.
Its topology payload has `kind = proof`, a predicate, arrays `groups` and
`topics`, and nullable `operand` and `number`. The topology reader checks
the predicate's arity and scalar shape. General formulas use canonical
parenthesized text in `operand` with a null number. The reader parses,
sorts and reprints that text for equality. The compact multiplier and
lower-bound encodings remain valid. The endpoint family carries these
rows. The selected engine and verdict appear with the same typed law in
the optional `MANIFEST.json` array `obligations`.

### Immediate repetition of a repository method

For a resolved `@idempotent` method, let `step(s, x) = (s₁, reply₁)`
and `step(s₁, x) = (s₂, reply₂)`. The law is `s₂ = s₁` for every
receiver state `s` and argument vector `x`. The calls are serialized
and consecutive. Replies may differ. This law gives no guarantee after
an intervening write and implies no durable deduplication.

`hale verify --lean` reports these markers separately from claim
ordinals, even without a claims block. The optional `idempotency`
array in `MANIFEST.json` identifies each method by its model function
and owning locus. `@not_idempotent` asserts no such law. The report
leaves ordinary checking, builds and claim verdicts unchanged.

A selected, successfully projected chain of ordinary method calls
can expose the same proof opportunity without a repository. For each
such chain with no marker the compiler checks the terminal operation
and attempts composition through each resolved call. These results
appear in `inferred_repetition`, separately from `idempotency`, with
the same statuses, proof rules and conditional contracts. Discovery
introduces no claim ordinal. A refuted leaf can still have a proved
postcondition and independent evidence of preserved state on failure.
The leaf counterexample does not automatically refute a caller that
can supply only a subset of the inputs.

When the callee proof is unavailable, the compiler still checks
repetition on the complete argument substitution and post-state
of each selected caller. `method_projections[].direct_repetition`
reports this result separately from the unresolved composition.
A positive result gives `invocations_F` and `lost_retry_F` on the
functional caller, including a private step before the retry.
A counterexample gives `retry_witness_F`, a theorem that the two
actual invocations on a concrete state and request have distinct
post-states. Its arguments appear on the theorem itself. The
application-level result supplies no store simulation or external
history contract. This check reuses the same repetition search, including
the preconditions on admissible list counterexamples.

An admission test can select several post-state words, such as a
list count and the corresponding element. When a comparison and
one of its result branches both read words selected by the same
condition, the case split resolves the shared condition first.
When that condition itself reads a word selected by an earlier
shared condition, the split follows these dependencies inward before
recording an assumption. Substitution then applies to the comparison
and the selected value on the same path. This ordering also applies to
ordinary scalar conditionals. The discovery budget is unchanged.
Replay checks the original obligation with its original guards.

The scalar projection uses a monomorphic repository whose state consists
of `Int` fields. Explicit arguments and replies may be words or flat
records of required words. Methods may also return unit. Record paths
follow declaration order even if a constructor lists them in a different
order. The body may contain local bindings and direct or singly guarded
field assignments. Arithmetic wraps at 64 bits. A local
captures the value at its definition. Every write sees earlier writes.
The same variables supply both calls' arguments. The proof checks the
entire final state of each call. Other methods and constructors need no
summaries because the theorem quantifies over arbitrary starting words.

A receiver can combine signed words with owned flat records and
`bounded[Int; N]` fields of capacity 1 to 16. Each list occupies a
count and logical elements in order. Zero represents inactive elements.
This convention gives a unique observation and does not assert physical
erasure. `lists` identifies each path, count slot and capacity in the
corresponding projection. The entry count must lie between zero and
capacity, as reflected in the postcondition's premise.

The list operations use the same update terms as `invariant` and
`preserves`. A method captures all changed words of one operation
before installing any of them. A failed discarded push or set has
no effect. `clear` and `truncate` retire inaccessible elements. A
repetition proof covers the stronger step over arbitrary input slots.
A refutation must start with valid counts and the canonical inactive
elements. Potential aliasing between a record argument and a receiver
record, or an external list mutation, prevents this projection.
Logical fields must correspond to separate runtime storage.

For every projected method, including a refuted or unresolved retry,
the package also states the sequential frame program. Each
`HaleIR.Put` evaluates its right hand side in the preceding frame.
The first slots hold the receiver and the arguments. Each binding
uses a fresh local slot. `HaleIR.runWrites_bind` relates this execution
to ordered substitution, and `runWrites_append` composes two sequences.
The separate `method_projection_<id>` root checks the emitted update,
return value and admission decision against typed execution for all
inputs. The manifest names it in `projection_theorem`. Extraction of
the ordered instructions, slot identities, guards and return expressions
from the checked syntax is trusted. Substitution into the final
expressions is checked by the kernel.

A fallible method may begin with one or more guards that each exit
with a named, payload-free error variant. In source order, the first
matching guard selects the error and leaves the receiver unchanged.
Otherwise the success update runs and returns its value. The generated
`HaleRetry.guarded` step keeps both outcomes in `Except`. The separate
`failure_preserves_<id>` theorem checks the state on rejection even
when the repetition law is unresolved or refuted. The package records
this root in `failure_theorem` and the ordered variants in `rejections`.
Replay checks the actual guards twice. A positive proof needs equal
post-states when both calls succeed. If the first call fails, the
second sees the same inputs. If only the second fails, it leaves the
first post-state intact. Any counterexample must survive both guards.
The projection supplies no rollback after a write. In particular, a
late failure or external write requires other evidence.

To bound kernel reduction on large signed constants, the prover can
generalize closed operands to additional words, prove the stronger
law and specialize that theorem to the original expressions. A failed
generalization leaves the law unresolved. A refutation must use the
original step and a concrete state and request.

| Status | Evidence |
|---|---|
| `proved` | A theorem of `HaleRetry.idempotent` for the emitted single step. |
| `refuted` | A theorem of its negation, using the recorded state and arguments. The witness may be outside the states reachable from the constructors. |
| `assumed` | An unprojected marker and a reason. Calls including external stores, late failures, error payloads and unsupported collections require further evidence. |
| `unresolved` | A projected step with no proof or counterexample within the search budget. |

Only the first two statuses name repetition roots in `Proofs.lean`. The kernel
checks both applications of the same definition. `--check-lean` checks
the package, including counterexamples. Emission alone gives no kernel
result. The source projection, exclusive access during the calls and
the correspondence to runtime storage remain trusted.

### Repetition through a method or callable seam

The application model follows incoming method calls from annotated
repository operations. It intersects the checked declaration at the
call expression with the direct call relation. A callable seam has
ordinary methods after expansion. Each hop must have one direct call,
no loop or hidden default, and a complete pure projection for the
remaining bindings, arguments and reply. An unused binding still
executes. A failed hop leaves its dependent callers unresolved, without
changing the evidence for its callee.

A call on the same receiver can transform inputs and replies without
reading receiver storage. A child call can also read the parent's
other `Int` fields. Those fields form a frame, and the child supplies
the rest of the state. An adapter takes explicit signed words or
flat records of required signed words. Its callee takes words and
returns one word. The adapter returns a word or a one-field record.
The input to the callee cannot depend on mutable child storage.
These conditions are sufficient for composition, not necessary.

A fallible callee must have a substitute reply in the caller, written
`or expression`. It may use the captured inputs and preceding locals.
The emitted `adapt_F` selects the success word or evaluates the
substitute on a typed rejection, then passes that word to `resume_F`.
The manifest names this choice in `rejection_handler`. The caller
postcondition covers both branches. A direct scalar observation of
the fallible callee remains open. A refusal to execute and a lost
reply are separate observations in the storage contract.

`capture_F` runs the request-side bindings in order with
`HaleIR.runWrites`. `request_F` reads the callee inputs from that
frame. `resume_F` saves the reply into its own slot, runs the
remaining bindings and evaluates the final result. The retry and
functional proofs refer to these same definitions. This checks the
substitution of locals and the reply used in postconditions against
the actual call frame. It assumes that the ordered bindings, their
slots and the call target were extracted from the checked source.

When the two projections meet, `method_projections[].retry` names
`pack_F`, `unpack_F`, `retry_view_F` and `functional_retry_F`.
The first two convert the declaration-order receiver and the nested
parent/child state in both directions. `HaleRetry.Agrees` requires both
round trips and equality of the whole post-state and the adapted reply
for every input. At a call this uses the corresponding callee theorem.
A one-field record reply becomes a present word. An admission error at
the operation keeps its typed tag.

`functional_retry_F` transports repetition along that correspondence
and checks the result of `Functional.invoke_F` against `method_F`.
The backend can therefore establish the same observed execution for
the functional and retry proofs through a single binding. The theorem
gives no evidence about external events. The store and history
contracts below remain separate obligations. Two isolated proofs of
repetition alone could not establish this correspondence.

The unconditional `method_projections[].retry.invocations` root
`invocations_F` characterizes the finite histories of completed
`Functional.invoke_F` calls on the same request, including an empty
history. For each positive length, the first reply and state are
the projected method outcome at entry. All later calls preserve that
state and produce the reply at that state. This reply can differ from
the first. The equivalence proves both that every such history occurs
in the model and that no other completed history occurs. It includes
typed errors at an operation and the transformed replies of a caller.

The observer may record any function of the logical entry state,
request, post-state and reply. This is distinct from observing physical
I/O. An external attempt may never reach the method, or an answer may
be lost after execution. Those cases require a simulation.

The conditional `method_projections[].retry.history` theorem
`functional_history_F` consumes a simulation of every attempt. Its
`provider` names a sufficient theorem, `reports_F`, under the store
contract below. A different implementation may supply the simulation
directly. The theorem uses `Simulates.reindex` to transport the whole
history and state classification through the checked conversion.
It observes the functional post-state in declaration order and the
specified reply encoding. Both event functions compose with `pack_F`,
including the refusal trace. Every notice keeps its position. The
simulation premise supplies the event and failure guarantees. It does
not follow from matching return values or retry laws.

`HaleIR.eval` evaluates the adapters. The emitted step applies the
selected callee's definition once, keeps its entire resulting state
and adapts its reply. `HaleCore.Retry.throughChild_repeat` and
`throughSelf_repeat` lift the callee's repetition theorem. With a
nonempty parent frame the result also proves `HaleCore.Retry.frames`
for every invocation. The frame result applies to that step only.
It does not constrain unrelated methods of the parent.

In the `idempotency` inventory a row with `source` equal to
`composition` identifies a caller. Successful rows name the resolved
callee, child field or same receiver, state paths, argument paths,
reply field when present, and preserved outer fields. Each theorem
checks its call edge in the projected slice or in `full.edges` when
the derivation is present. The dependency audit requires the callee's
proof first. Before folding imports, it also compares each reported
callee with the direct method theorem dependency in the Lean proof
body. A transitively reachable method cannot stand in for that callee.
The checked body, its projection and the mapping of
logical fields to runtime storage remain inputs. Neither a linked
dispatch proof nor an external commit follows from the model.

### Moving the retry theorem to a store

A proved method also carries a conditional `storage` row. Its
`operation` is the resolved leaf function. Its `projection` names
`implements_F`, and `theorem` names `after_commit_F`. Ingestion checks
the leaf identity at each hop and audits both proof bodies. These are
additional roots, separate from the ordinary claim ordinals.

The store supplies `HaleCore.Retry.Boundary`, a view of physical state
and a commit relation indexed by function and input. The premise
`Implements` requires every commit of that operation to yield the
observed state of its ordered execution, including any admission
guard. The projection proof rewrites this execution to the logical
step. Caller boundaries adapt the actual request along each checked
edge. At a child call the parent frame must be preserved. The result
allows the journal and replies to change.

`AfterCommit` starts with a **known commit**. It covers any finite
number of immediate retries with the same request. At each retry,
evidence must establish either a commit of the same operation or an
unchanged observed state. This disjunction can cover an uncertain
acknowledgement. A failure code by itself establishes neither case.
A request that never took effect can still change the state on retry.
Intervening writes and durable recovery are outside this theorem.

`Implements.agree` compares two implementations on commits with the
same initial observation, input and specified transition. It says
nothing about equality of replies, failures or other effects. Matching
claim verdicts alone do not establish the transition premise.

### Replies, effects and loss over a retry history

The separate conditional `storage.history` roots are `reports_F` and
`history_F`. A physical action relates a store, input, resulting store,
notice and ordered list of externally selected events. A notice is an
answer, a refusal before execution, or loss of the reply. An answer
can contain a source-level rejection such as a conflict. Such a
rejection follows the guarded method and preserves the logical state.

In addition to `Implements`, these roots require `ReportsWith` at
the named operation. The runtime must establish which transition
and ordered event sequence each attempt realizes.

- An executed operation produces its actual reply unless the reply
  was lost. Its physical transition must be a named commit, or an
  admission rejection with unchanged observed state. Only the actual
  pre-write guard named by `uncommitted_rejection` qualifies. The
  compiler proves the read-only result from that guard. An operation
  without a guard requires a commit for this branch.
- An attempt stopped before execution can be refused or lost. Its
  observed state must be unchanged.

The trace functions `events` and `stopped` select the ordered events
for these two cases. Both are routed through the same captured
request to the operation. Choosing empty traces imposes silence on
that observation. It makes no statement about unobserved effects.
The runtime must realize the lifted call, including its reply and
the preservation of the parent frame. The simpler `Reports` contract
requires commits for all executions and silence before execution.

`Simulates` is inclusion of observed actions. It composes with a further
projection and lifts through a child or a call on the same receiver.
It does not assert that another implementation allows all the same
actions. For every finite history of immediate attempts, `ServiceWith`
preserves the notice and event list of each attempt, with multiplicity.
The last observed state is either the initial one (all attempts were
refused or lost) or the single-step result (some attempt was answered
or lost). An answer forces the single-step result. Loss alone does not.
These results include the empty history and assume no intervening
operation. They impose no progress or eventual delivery condition.

### Private steps in one service history

The additional `method_projections[].retry.lost_retry` root
`lost_retry_F` uses the actual `Functional.invoke_F` twice. In the
model, the first call executes, its acknowledgement is lost, the
private journal changes, and the retry produces the receipt at the
first post-state. For every journal type and every two journal
values, both this concrete history and its visible history exist.
The hidden value never occurs in the method signature or the
author's claims. The journal projection `Prod.fst` already determines
the abstract state at each step. The proof needs no search over
relations between private and abstract states.

The additional conditional root `private_history_F` is named in
`method_projections[].retry.history.internal`. It accepts the same
visible simulation as `functional_history_F`, including `reports_F`
under the store contract. It also requires `Silent observe inner`.
For every internal transition the state observation must remain
equal and the selected ordered event list must be empty.

The backend supplies a history of `HaleCore.Retry.steps run inner`
on the same serialized request. Each visible attempt is tagged
`some` with its actual notice. In particular `some .lost` is distinct
from `none`, the absence of any notice on an internal transition.
The binding must preserve the tags as well as the state and event
observations. Reclassifying an attempted dispatch as internal requires
evidence that no specified observation, including loss, occurred.

`Simulates.explain` extends one abstract history by induction. Each
visible step starts at the abstract post-state of its predecessor,
transported across any private steps by the very same projection.
`PrivateService` keeps the notice and event sequence per attempt,
checks equality of the concatenated traces and classifies the final
state. Its `record` proof can annotate every visible row with the
projected post-state of that transition, even on refusal or loss.
For every such annotated concrete execution the `states` proof
preserves all those observations together in one abstract execution.
The state labels stay separate from the ordered events. No observation
may be discarded solely because the state was unchanged.

This result does not prove that a particular runtime
identifies all attempts correctly, that a private write never aliases
observed storage, or that a store committed merely because a request
lost its acknowledgement.

### A reached pair in a run hook

With `--lean-derive`, a `lifecycle_pairs` row selects a contiguous
interval in an explicit run hook. The row records the hook and owning
locus, the start statement, the ordinal in the hook's ordered typed
calls, both source site identifiers, the handler and receiver path,
the request binding and signed word, reply destinations and optional
private increment. A binding number is local to this trace. A null
destination means that the source discards this result. A site number
can skip because calls outside this relation also receive site numbers.

The extractor joins direct calls by source provenance and resolved
declaration. It checks each receiver field against typed parameter
accesses. Record literals must name all their fields. Unknown operations,
aliases, control flow and assertions form barriers. An unsupported
statement can separate two independently checkable intervals. A write
through a local field invalidates previously recorded record bindings.
The original method projection can still refuse the entire method when
it cannot rule out writes through borrowed fields.

`lifecycle_H_P_F` checks the chosen interval against `lifecycleTrace_H`,
the exact successive sites and the edge from H to F in both
`lower.callSites` and `full.edges`. This first execution rule supports
one immutable literal word or single-word record, two calls on the same
receiver using that binding and an optional addition to a disjoint
sibling word. The caller interpreter reads that slot, executes the
resolved invocation twice, saves just the requested replies and applies
the actual wrapping increment. For every entry state and selected event
function it preserves both ordered outcomes, including a discarded
result. The final receiver state equals the first post-state. The
theorem uses `method_behavior_F`, `invocations_F` and `lost_retry_F`
directly. The last proof also supplies a possible delivery with the
first acknowledgement lost when the caller discards it, performs the
private write and saves the next result.

In `tests/lean/verification/settings.hl`, the calls with level 18 and
the later pair with level 27 each qualify. The reset and late write
have different inputs. Dropping a reply alone cannot establish a
transport failure. The caller must reach this segment with serialized
access to the receiver. Hiding the private write in a delivery history
requires that its state and events are outside the declared observation.
The execution result still records the write. Source extraction, the
mapping of binding and site identifiers, and the association of the
selected state with a concrete receiver remain trusted until bound by
a target proof. No lifecycle row increases claim or linked coverage.

`ingest-lean --package` checks each reported interval against the
imported `Lifecycle.Checked` proposition for its exact method, trace,
segment and request. It reads the owner, hook, positions, sites, slots,
receiver, reply uses and optional private increment from those same
definitions. A different request, changed receipt binding or relabeled
journal write fails the audit even if the proof dependencies match.
These checks relate the report to the package. Independent source
comparison still requires a fresh projection with `--check-lean`.

### Saturation over selected laws

A proof projection over a finished application model may supply a
table of scoped first-order statements. Keys identify obligations
by provenance. They never establish a proposition. Each ordered
data binder has its own sort. Each variable is a data ordinal within
one statement. The producer must preserve symbol identity, application
order and sort identity, including distinctions such as wrapping versus
unbounded arithmetic. A projection that cannot preserve a domain or
binder dependency must decline it. Local assumptions occupy a separate
ordered list. Their indices cannot denote data variables.

Only an explicit proof request may run the shared worklist. The
checker first tries each goal in isolation. Accepted seeds have round
zero. Each later round sees only facts accepted in earlier rounds.
A typed application supplies one argument per data binder and one
justification per assumption. A justification uses a target assumption
or an earlier checked fact with all its arguments and assumption
indices. An equality step can follow one or two oriented links.
An equality may use the identity argument for an otherwise undetermined
slot when both ordered binder lists have identical sorts. Each premise
still needs a justification after substitution.
Congruence lifts one such link into one position of an otherwise
identical application. Intermediate results become available together
at the end of the round. The worklist revisits open goals when a
conclusion or a rule premise can be affected. It does not synthesize
new claims.

The independent evidence validator checks scopes, signatures, exact
substitution, argument and premise counts, path orientation and strict
round descent before the producer-specific proof checker admits a
step. Replaying a selected proof requires its complete earlier evidence
and new seed checks. Producers must bind the table and checker to the
same model. No serialized verdict, source proof or unchecked law may
stand in for that check.

The default search stops at 32 rounds or 1,000,000 work units. Seed
checks, goal visits, candidate scans, assumption scans, pattern matches
and substitution visits consume work. A statement has at most 4,096
nodes including binders and assumption entries, with term depth at
most 64. A limit leaves unfinished goals open. A fixed point means
only that the implemented rules admitted no additional obligations.
Ordinary checking and runtime compilation do not request this search.

### Bounded backward search and intermediate lemma synthesis

An opt-in proof request may also run bounded backward decomposition
(`hale_types::proof::closure::search`) over the same immutable law
table. When forward saturation reaches a local fixed point with open
source goals remaining, the engine expands open goals and subgoals
backward one layer at a time:

- **Congruence decomposition** peels a single differing argument of a
  common application into an equality subgoal, or splits a
  multi-argument difference one position at a time through an
  intermediate application term.
- **Bidirectional equality peeling** steps one verified equality edge
  from either endpoint of an equality goal, leaving the residual
  equality as a subgoal.
- **Backward rule application** matches the conclusion of a published
  conditional fact, completes any rule binders absent from the
  conclusion by matching premises against local assumptions or
  published facts without guessing arbitrary inhabitants, and emits
  each undischarged instantiated premise as a scoped subgoal.

Every synthesized subgoal keeps its parent goal's ordered local
assumptions and projects its data binders to the variables referenced
by those assumptions or its conclusion in their original relative
order, so identical intermediate propositions share one canonical
lemma. Synthesized candidates live in a separate `lemmas` table
disjoint from the source `table`, must use only sorts and symbol
signatures present in `table`, and never enter round zero: the
independent checker is called with `None` only for source seeds.
During checking and replay (`replay_search`), the published lemma
table supplied to the checker contains only lemmas accepted in
strictly earlier rounds (`round < current_round`), ruling out
same-round support and cycles. Deduplication against both source rows
and previously generated candidates prevents backward cycles, and
unreached synthesized lemmas are pruned from the returned evidence.

Default backward search limits are 32 rounds, 1,000,000 work units,
decomposition depth 4, and 256 synthesized candidates. Exhausting any
limit leaves unresolved goals open without promoting partial rounds.
`replay_search` re-validates the source table, every synthesized
lemma, every round boundary and every rule application independently
before calling the producer checker.

## Claims as theorems: the generated Lean package (F.69)

`hale verify --lean <dir>` writes the judgment out as a Lean 4 package:
the model as a definition, every certified claim as a theorem, and
every theorem's proof a certificate the compiler emits and a verified
checker re-checks (RFC #2332; spec/decisions.md F.69). The package is
how a program's claims are confirmed by a kernel that shares nothing
with the compiler.

**Inputs.** A model package takes the Hale program. The optional
`--lean-artifact <file>` adds linked bytes for a target observation.
The compiler regenerates the package on every emission.
`hale verify --lean-check <dir>` refuses a directory that differs from
a fresh emission by one byte or holds a file the emission does not
write (the `hale fmt --check` contract; `lake build`'s own residue,
`.lake/` and `lake-manifest.json`, is neither counted nor checked), and
`hale verify --check-lean <dir>` refuses a file whose digest is not the
one `MANIFEST.json` states before it runs anything. A claim the vocabulary cannot state is
stated by growing the vocabulary, never by a proof written elsewhere.

**Model verdicts.** A theorem is emitted only for a law row the
judgment certified (`holds`). A row
that is violated, uncertified or invalid is named in the manifest
under `not_emitted` with its verdict and reason, and so is a certified
row the current projection cannot carry. A certificate Lean refuses is
a **soundness bug** in the judgment or the projection: `--check-lean`
fails the build, names the law row at its source line and says so. It
is never an override and never a reason to change the package.

### Term proofs

For ordinals in `term_proofs`, `Proofs.lean` states a conjunction over the
selected members directly. The `Claim` and `Cert` lists enumerate graph
rows. A value theorem uses the projected operations over `BitVec 64` and
universally quantified inputs. Lean checks the identity independently of
the compiler's affine normalization. With opt-in `--lean-derive`, the
value and product engines also construct and replay typed algebraic
certificates (`lean/Verification/Algebra.lean`) over resolved parameter
and expression meanings (`Meanings`): multivariate polynomial identities
and odd-unit ideal reductions in `Z/2^64Z`, stratified `SignedFits`
no-overflow bounds, linear Farkas / Chvátal-Gomory refutations, guarded
integral cancellations, enforced `Kind::Range` hypotheses, and uniform
`Kind::Quantity` unit obligations (`HaleIR.Quantity.ExactArithmetic`).
For a conditional, Lean checks the selected branch certificate against
its own proposition before simplifying the enclosing goal. Simplification
can close that goal by reflexivity. Otherwise the checked branch proof
must discharge the remaining goal.

Distinct identities, incompatible unit dimensions or denomination scales,
incompatible point origins, descriptive quantity ranges, and overflowing
or lossy conversions are rejected or refuted with concrete counterexamples
rather than coerced to raw words; default `hale check` and `hale verify`
without `--lean-derive` incur zero algebraic search overhead. A range
theorem quantifies over the declared bit width. A progress theorem checks
the expression's control projection in `lean/Verification/Control.lean`.
Source extraction, group selection and faithful projection remain trusted.
These statements do not imply correspondence of machine results.

### The trusted base

Model proofs use the following trusted components. The extensions above
also depend on their stated projections and assumptions.

1. Lean 4's kernel, at the toolchain `lean/HaleCore/lean-toolchain`
   pins (one per hale release; the generated package copies it).
2. **HaleCore** (`lean/HaleCore`, Lean core only — no Mathlib, no
   Batteries, nothing fetched), vendored in this repository and
   embedded in the compiler: the `Model` types, the `Claim` syntax
   and its denotation `Claim.holds : Model → Claim → Prop`, the
   `Cert` types, the checker `check : Claim → Model → Cert → Bool`,
   and `check_sound : check c m k = true → c.holds m`, proved once
   per claim family and rebuilt by CI's `lean` job.
3. The derivation source → model (`derive_application_model_over`),
   and the compiler's projection of the model into HaleCore's
   `Model` (`crates/hale-cli/src/verbs/check/lean.rs`) — narrowed by
   § The reference derivation: a package emitted with `--lean-derive`
   proves that the reachability graph's edges, the function publishes,
   the subscribers at each topic, the locus subjects and the routes it
   states are what HaleCore derives from the program's lower rows, so
   what stays trusted of the derivation for those relations is the
   lower rows themselves (the typed call sites, the send and
   subscription sites, the bindings, the absorbed publishes, the
   subject and topic tables) and the carried calls the manifest counts.
4. The reading of `lake build`'s exit status and diagnostics.

Not trusted: the judgment (`judgment.rs` and the engines), the
certificate construction, the emitter's formatting, Lean's elaborator
and tactics (the kernel re-checks every proof term). `native_decide`
is never used: every proof is `check_sound … (by decide +kernel)`, the kernel
evaluating `check` on the stated rows.

### The package

```text
<dir>/
  lean-toolchain            pinned, copied from HaleCore
  lakefile.toml             two libraries, HaleCore and Hale (no dependencies)
  HaleCore.lean, HaleCore/{Version,Model,Claim,Check}.lean
                            the trusted base, byte for byte
  MANIFEST.json             schema, core_version, analysis_semantics_version,
                            shape_hash, law_digest, program, atoms[], theorems[],
                            not_emitted[], files{path: sha256}, and
                            toolchain{lean, compiler, inputs_digest}
  Model.lean                def model : Model := { … }, rows sorted. Each definition holds at
                            most 256 rows. Long lists of group members and exclusions use the
                            same limit within a row. Appending the parts preserves index order.
  Claims.lean               def claim_<ordinal> : Claim, one per certified law row,
                            and def claims : List Claim in law ordinal order
  Certs.lean                def cert_<ordinal> : Cert, and def certs : List Cert
                            Closure certificates over 256 functions append lists of at most
                            256 indices in the original order. The kernel checks the full list.
  HaleEquations<N>.lean     optional support modules for large structural proofs
  Proofs.lean               theorem c_<ordinal> : claim_<ordinal>.holds model :=
                              check_sound claim_<ordinal> model cert_<ordinal> (by decide +kernel)
                            and, when the model has any `groupDefs`,
                            theorem groups_defined : groupDefsOk model = true
  Main.lean                 imports the evidence and exposes source names
```

For large structural packages, equation definitions, local induction
helpers and individual call proofs move to numbered modules. A new
module starts at the next comparison after at least 6 MiB of this
support code. One comparison stays together regardless of size.
Each module imports its predecessor. Closed finite table checks can
be reused by qualified name across these imports. Local phase
proofs stay within their module. The claim, projection, capacity and
byte-output roots stay in `Proofs.lean`, with the same dependency and
origin checks. The manifest includes every generated module digest.

After `import Main`, use `#check HaleClaims.Demo.once` for the claim
named `once` in `main locus Demo`. A library alias or constitution
name also qualifies its claims. Each declaration retains the Hale
statement as documentation and uses the original ordinal as its proof.
An open claim has no theorem. A recovery counterexample has a separate
name such as `HaleCounterexamples.Demo.once`.

For a free function's signed word postcondition, `Main.lean` can name
the projected expression with a transparent `HaleFunctions` abbreviation.
The public type keeps the input and universal binder order, the group
conjunction and the signed comparisons on wrapping 64-bit words. Only
`result` occurrences become applications. Expanding them must recover
each checked condition exactly. An unsupported member or an ambiguous
name keeps the whole original type via `type_of% @_root_.c_N`.

A topic's `no_silent_loss` uses `HaleCore.Claim.holds` on the same
model with a transparent name for the topic index. A keyed session
uses the full `HaleHistory.Keyed.Checked` or `Identified` predicate.
The name of its projected rule records both topics and the key field.
It abbreviates `HaleHistory.Keyed.direct`. Those source labels add no
premises about dispatch or storage. In particular, the recovery
equivalence still requires retention and atomic commit for a guarantee
across restart. Lean checks each displayed type against its ordinal.

A linked binding gets its own name, for example
`HaleLinked.Demo.once.c_2_bytes`. Its type retains the observation and
assumptions of that particular binding. Other claims in the same
package may have only a model theorem. Ordinal declarations remain
the roots for package ingestion and dependency audits.

`MANIFEST.json`'s `theorems` rows carry each law row's ordinal, name,
the theorem's line in `Proofs.lean`, and the row's provenance (source
path, byte span, line and column), which is how a refusal is reported
at the claim. `files` carries a SHA-256 per emitted file but itself.

### Translating Lean declarations

`hale ingest-lean --translate --module MODULE ROOT [ROOT ...] -o NEW_DIRECTORY`
imports named declarations from a trusted, built Lake project in the
current directory. It runs project code. Root order is immaterial.
Duplicate, missing or noncanonical names fail extraction. The dependency
audit, supplied JSONL and package modes are separate.

`Expressions.lean` reads the imported kernel environment. Each row of
`expressions.jsonl` (schema 1) identifies the declaration and its module,
Lean version and revision, kind, safety, universe parameters, root status,
type and definition value when present. Its postorder expression graph
retains applications, binder names, kinds and domains, de Bruijn indices,
lets, projections, universe levels, literals and structured name components.
Newer kernel byte-array literals retain the constructor and escaped
bytes in `literal.repr` and have no word interpretation. Metadata
annotations and theorem proofs are omitted. The extractor also
follows up to 512 safe monomorphic word helper definitions across imported
modules. Other dependencies remain named references.

`main.hl` is one ordinary seed. The translation uses the application
model's word terms, conditions and formulas. It expands pure first-order
calls and lets, then emits exported functions and named `require ensures`
claims. The singleton subject is a total nullary function. Its unused
return value adds no variable or precondition to the statement. The
translator checks the generated source again through the ordinary
frontend, matching function parameters and terms, claim subjects,
binders and formulas. It never asks the proof search to accept a claim
on the strength of a source theorem.

Build the sealed ownership graph described below from translated
declarations only. Its dependencies are named references in the
extracted types and values between these declarations. No theorem
proof edges are available in this mode. The original free exports
remain the word bodies. Each owning locus exposes a typed method
that calls its export with the original parameters in order. For
a claim the method evaluates the pointwise Boolean predicate and
the owning `TheoryLaw_N` constitution retains the quantified law.
Reparse and check the call and argument order, or the pointwise
formula with implication expressed as disjunction with the negated
premise. Only the claim is submitted for universal proof. Adopt a
separate `ProofLaw` for sealing and layering. An empty translation
has no synthetic theory or structural claim.

* Each `Int64`, `UInt64` or `BitVec 64` value uses the same 64 bits in
  Hale `Int`. Supported word operations include literals through 64 bits,
  sign negation, addition, subtraction, multiplication, bit-preserving
  conversions, equality and disequality. Signed comparisons also accept
  explicit signed views of words. Unsigned order and arbitrary-precision
  arithmetic stay unsupported.
* Theorem parameters of type `Bool` decode a word as true exactly when
  it equals one. The correspondence file uses the checked surjectivity of
  this representation, including a preimage of false. Boolean expressions
  support and, or, not and equality to a Boolean literal.
* Outer word quantifiers, nondependent hypotheses, negation, conjunction,
  disjunction and biconditionals lower to ordinary claims. Proof binders
  still shift variable indices. Using proof values in computations,
  higher-order arguments, polymorphic inputs, recursion outside the
  expansion budget and opaque definitions cannot earn correspondence.
  The translator allows at most 32 parameters and 120 expanded term nodes.
* `HaleTranslationWords.lean` replays the same expressions used by
  ordinary proof packages. It is compiled before importing the source
  module, so local arithmetic instances cannot redefine the target.
  `Correspondence.lean` checks pointwise word equality with the original
  function or equivalence to the actual kernel type of the original
  theorem. This checks the translation under the declared representations.
  The compiled module, toolchain, extractor and frontend projection remain
  trusted. Neither source proof integrity nor linked execution follows.

`coverage.json` distinguishes explicitly selected roots from helpers.
Each row gives either a translated symbol with parameter positions, names
and type mappings, or an unsupported reason and no symbol. Unsupported
roots contribute to the denominator even when nothing translates. A
symbol is `lean_d_` followed by the lowercase hex of the UTF-8 canonical
name. Parameter `pN` is local to that declaration and zero-based position.
The mapping is stable when roots move or unrelated declarations are added.
Names that cannot be rendered unambiguously remain unsupported.

Each translated row adds `locus`, `layer` and `method`. Claims also
identify their `constitution`. As in the audit, `loci` lists owners and
their members, using translated symbols. Unsupported rows identify
`failure_stage` as `lowering` or `correspondence`. A translated claim's
`independent_proof` records the ordinary model judge's ordinal and verdict.
When the frontend supplies a structured proof diagnostic it is copied
unchanged under `diagnostic`, joined by ordinal. Without one, an
`uncertified` verdict does not identify a search limit or unsupported
reasoning. A `violated` verdict is a counterexample. A model verdict
alone does not certify a Lean proof package.

`hale ingest-lean --check-translation DIR --module MODULE ROOT [ROOT ...]`
regenerates the selection in a fresh directory, runs the same checks and
compares all six files byte for byte. It does not execute supplied replay
files. Run this in the original trusted project. A successful check
preserves unsupported rows and reproduces the recorded verdicts. Open
claims do not fail correspondence. Regenerate a directory from an older
emitter before comparing the new source layout and report.

### Scoped kernel data

`hale ingest-lean --kernel --module MODULE ROOT [ROOT ...] -o DIR`
selects exactly those declarations in a trusted, compiled Lake project.
This projection is independent of the word fragment and of proof search.
It emits `Expressions.lean`, `expressions.jsonl`, `main.hl` and
`coverage.json`. The corresponding `--check-kernel DIR --module MODULE
ROOT [ROOT ...]` regenerates all four files in a fresh directory.
Neither path runs source from a supplied replay directory.

The raw schema 1 expression DAG above is the syntax prefix of each
row. In this mode it also contains the right hand sides of recursor
rules in constructor order. Rule roots, field counts, inductive families,
mutual blocks and recursor arities preserve the compiled form of
recursion. A reference to a recursive declaration remains a constant.
The extractor does not unroll it, reconstruct surface recursion, or
read a theorem's proof body as a definition.

A context is empty (zero) or a link to a preceding context and a
binder. Only the body of a lambda, dependent function or let extends
the context. Each distinct pair of syntax and context has one
postorder occurrence. Its child edges follow the constructor's slots,
and its type is another syntax index in that context. Inferred types
may add nodes beyond `syntax_nodes`. They do not themselves require
further occurrences. Lean instantiates the locals, infers the type,
checks application domains and the result of substituting the actual
argument in the dependent codomain, then abstracts the locals back
to indices. `proof_binder` identifies a propositional domain, retaining
its position even when later binders name data. Proof arguments and
instance arguments occupy their original slots. An annotation failure
keeps the raw graph and records a reason without partial typing evidence.

Under the recursive design's H1, H2 and I4, one method on a sealed
theory returns the finite data of one declaration. The types
`ExprId`, `ContextId` and `UseId` use distinct integer indices. They
index rows and impose no machine representation on mathematical
values. Constructor-specific records carry positional links.
Attribute strings carry JSON for the other labels, including structured
names, universe expressions and literal payloads. Shared syntax has a
single slot per declaration. Links to selected declarations join by
structured name (H12). The module ownership graph condenses direct
syntax references using the same tower as the dependency audit.
References from inferred annotations are marked separately.
Unselected names stay explicit at the selection horizon (H11, I8).
Neither a constant reference nor a proof argument creates an event
or an executable call edge.

The compiler checks postorder, closed roots, scope, reachability and
the correspondence between syntax children and contextual children.
It then loads the generated application, reads each returned record
back from the ordinary frontend at the declared owner, and requires
exact equality with the extracted row. This checks structural
correspondence relative to the extractor. No claim of mathematical
validity, executability or absence of axioms follows from the graph.

### Proof recovery from scoped data

The opt-in `--kernel --prove` pass consumes the records recovered from
the Hale frontend. It does not change the record layout or the generated
structural laws. Only closed, safe, monomorphic theorem statements with
complete occurrence types are eligible. The projection maps an ordered
telescope into the shared exact index statement. A proof binder keeps
its slot in the de Bruijn environment and its position among the other
binders. It never becomes a data argument. Each finite domain refers to
an earlier natural argument. Natural sizes are unbounded even at zero,
where a dependent finite domain is empty.

The projection checks constructor identities, universes, argument
sorts and supported instances, including the particular natural
semiring for oddness. It stops expansion at the input limit published
by the verifier. Unsupported structure is a projection failure.
A projected statement is passed to the shared discovery entry point
without the source name, proof or proof dependencies. Failure there
carries the producer's reason, including unresolved search, unsupported
reasoning or an exhausted budget. None implies a counterexample.

The generated `HaleKernelProofs.lean` imports only Lean and is
compiled separately with the project toolchain outside the project's
search path. In a fresh environment the bridge checks each candidate's
owner, imports and axiom inventory. A second environment loads the
selected source module. It uses the kernel to typecheck the candidate
statement and compare it by definitional equality with the original
closed theorem type. A mismatch is a correspondence failure. Only a
successful comparison of an independently checked proof earns a
`holds` verdict. A compiler or replay failure aborts the command.
The checked graph remains available with an incomplete proof run.
The original theorem proof remains outside this process.

`--check-kernel DIR --prove` regenerates the four graph files,
`HaleKernelProofs.lean`, `KernelReplay.lean` and
`correspondence.json`. Replay recompiles the fresh candidates. It
does not load proof objects from the directory being checked.

If Lean's meta-level comparison declines an inferred argument type
against its application domain, ask the kernel for definitional equality
in the same environment and local context. Only a positive kernel
answer can recover that application. A mismatch or kernel exception
keeps the original syntax with an annotation error. This fallback has
no effect on execution eligibility or proof status by itself.

### Surveying a kernel extraction

`hale ingest-lean --survey-kernel EXPRESSIONS.jsonl -o NEW_FILE`
consumes one kernel extraction record at a time. It checks the entire
declaration's scope graph before dividing its syntax, context and
occurrence tables into pages of at most 4096 entries each. The pages
use the kernel record representation with declaration-wide handles.
The Hale parser reads each page back. All pages and the reassembled
graph must equal the input exactly. This checks structural round trips
only. It does not elaborate an application for the complete stream.

A successful command emits one JSON line per root with a digest of the
input line without its newline. A syntax-only row keeps its annotation
error. The theorem projection reports the position and head encountered
at refusal where available. The shared verifier supplies discovery
diagnostics. A candidate is unchecked until a separate compiled-module
run establishes correspondence. The input cannot establish typing
provenance or a proof verdict. Duplicate roots within a stream are
errors. Across shards the caller must check the complete root inventory
and all digests before counting results. Discard partial files on error.

### Auditing Lean proof dependencies

`hale ingest-lean [--fold-imports] (--module MODULE | FILE.jsonl) THEOREM -o NEW_DIRECTORY`
projects the named theorem's transitive dependencies into a Hale program.
Module mode runs Lean in the current trusted, built Lake project. The
extractor reads constants in the declaration type and in the body
separately. It requests theorem and opaque bodies, follows constructors
and mutual inductives, and inspects recursor rules. File mode accepts
declaration rows without running Lean. The dumper streams rows and
visits each name once. A display signature whose expanded tree reaches
8,192 occurrences or exceeds depth 128 is omitted with an empty
`signature`, null `stmt_bytes` and `signature_omitted: true`. The
kernel traversal of both dependency relations is independent of display.

Each JSON line names a declaration with `name`, `module`, `kind`, a
`signature` for display, Boolean `sorry`, `unsafe` and `native_decide`
flags, and two arrays of names, `type_uses` and `proof_uses`. An unknown
reference, unsupported kind or missing expected body contributes
`lean_hole`. A theorem, lemma, definition or opaque declaration needs
`body_present: true` or a positive `body_bytes`. An explicit absent or
zero-length body leaves a hole even if the other field disagrees.
Unresolved roots, roots other than theorems or lemmas and duplicate
declarations fail import.

The generated `main.hl` represents each projected vertex by one
`decl_N` method. Statement and proof edges use distinct `statement_N`
and `proof_N` methods, even when both mention the same target. Calls
stay on `self` within a locus and cross a direct child parameter
otherwise. The depth bound limits execution without pruning the
static graph. A single `headline_entry` visits every selected root.
Five ordinary `forbid reaches` claims check for holes, `sorryAx`, unsafe
declarations, native evaluation and extra axioms. The axiom policy
accepts `propext`, `Quot.sound` and `Classical.choice` and classifies
`sorryAx` separately. Native evaluation includes the reduction
primitives and the `_native` auxiliary axioms generated by the pinned
toolchain. Such axioms also count as extra axioms.

Non-hole vertices start in their defining module. When there is one
local module with non-root declarations, partition it by role into
definitions, lemmas and selected headlines. Folded imports retain their
own buckets. Holes start on the horizon grouped by module (or missing
name) prefix, two components for Mathlib and one otherwise, with an
overflow group after 64 prefixes. A folded vertex containing a hole
is itself on the horizon. Merge strongly connected groups, retaining
horizon status if any constituent had it. Assign a leaf layer zero and
each other group one plus the maximum layer of its direct children.
Order groups by layer, horizon first within each layer, then domain.
Number `Horizon_N` and `Theory_N` independently. Assemble each once
and pass the same receiver to all its direct parents.

Each such locus is `@sealed`. The adopted `ProofLaw` checks sealing,
forbids upward reachability from each layer, and forbids paths to
`lean_hole` that bypass the horizon. The last condition can hold even
when the independent `no_hole` policy fails. Schema 1 adds the owner
`locus` and `layer` to each declaration. The `loci` inventory gives
each symbol and parameter, kind, layer, source domains and modules,
member symbols and direct callees. Names from the dump never become
Hale syntax. Numeric slots are deterministic for a given projection,
and the original name identifies a row across projections.

New theorem rows also carry `hypotheses`. Each zero-based index
counts every leading forall, including implicit arguments. The domain
at that index must have sort Prop in the preceding telescope. A name
and bounded type preview are for display only. A failed type query
sets `hypotheses_incomplete`, and absence of the array means no
inventory was supplied. In a parent proof, a `bindings` triple
identifies the consumer theorem, hypothesis index and theorem heading
the actual argument at that slot. The original compiled declaration
and position identify the contract. Both theorem names must already
occur in that parent's `proof_uses`. Never add a consumer-to-provider
edge. This evidence does not resolve arbitrary redexes, local variables
or indirect providers. File mode checks references and positions only.
`shared_result_consumers` lists distinct other declarations using a
theorem in their bodies when there are at least two. This describes
reuse and has no scheduling semantics.

`--fold-imports` groups foreign declarations by the first component
of their module name, retaining each selected root. Uniting their
edges and flags can introduce paths. The original statement and
proof edges remain in `coverage.json` alongside declaration names,
Hale symbols, flags, holes, counts and hashes of `declarations.jsonl`
and `main.hl`. `closed_over_dump` means the reachable rows have no
known holes. A supplied dump can omit edges or entire declarations.

`hale ingest-lean [--fold-imports] --package DIR [--artifact FILE] -o NEW_DIRECTORY`
checks the listed file digests, builds the trusted Lake project and
imports the union of the manifest's model, derivation, execution and
linked theorem roots. It records the roots in `roots.txt`. A manifest
with no theorem roots cannot be audited. If supplied, the linked file
must match the manifest's byte length and SHA-256.
For a supplied Wasm module Lean also checks that the entire byte
sequence equals the imported `artifactBytes` used by the instruction
reader. This includes custom sections and trailing zero bytes. Omitting
`--artifact` leaves the external file unchecked.

Before folding imports, each direct artifact proof must be a theorem
or lemma with a body declared in the package's `Artifact` module.
This includes roots already selected in another role. Its dependencies
may include model and derivation proofs from other modules. Module
ownership alone does not check the meaning of an artifact theorem
or establish which executable supplied its bytes.

For a linked scalar `refines` group, the importer checks the complete
set of member IDs against `groupFns` in the imported `HaleIR.Refines`
law. A binding must identify one matching entry and use the model law
and that member's refinement directly. Its `HaleReference.Computes`
type must name the exact `run linked_F` and agree with the reference
expression in the law. The imported reference ID must match the
reported ID. The member and reference spellings are cross-checked
against the entry and the claim operand within the manifest.
Binding order is immaterial. A group without any bindings remains
model-only. This check does not infer a link from equal return values
or establish equivalence of other observations.

The package report counts each claim ordinal once, even with several
bindings. `open_ordinals` lists claims without a model theorem, with
their verdicts and reasons in `claim_rows`. `model_only_ordinals` lists
theorems without a target binding. Skipped derivations and executions
are recorded separately. An emitted derivation must name
`derivation_checked`. Each listed execution identifies a claim with a
model theorem and can appear only once across emitted and skipped
executions. An unchecked caller remains visible in
`call_sites`. Only explicit `instruction-semantics` and `template`
labels earn those counts. Missing or unfamiliar labels count as
`unknown`.

For scalar word entries, a binding for `ensures` or a named `theorem`
requires the compiled result theorem for each member of that claim.
The importer checks the entry, input order, refinement and source
conjunct used by the theorem. For a direct return equation it compares
the refined result with the specified value. For an existential return
it substitutes the refined value for the witness in the postcondition.
It then closes the original parameters, including any additional
quantified variables, and checks kernel definitional equality with
the corresponding model proposition. A weaker postcondition fails
even if its proof depends on the same declarations. Binding order is
immaterial. A partial group fails, while an entirely unbound group
retains only its model proof. Even without the optional `obligations`
array, each proposed claim binding must name the compiled binding
for that ordinal and, where applicable, its member. An invocation
or entry refinement alone cannot supply it. The existing invocation
assumptions and source freshness checks still apply.

If the manifest includes an `idempotency` table, the importer keeps its
method results separate from claim ordinals. Both a proved result and
a refuted result supply a theorem root. An assumed or unresolved result
contributes no theorem.

Both Lake modes execute project code. Use them only on trusted inputs.
The graph claims depend on the extractor, classification policy and
projection. The report sets `proof_reconstructed` to false. The audit
uses dependencies and does not reconstruct the original proof.
Manifest contents determine the coverage denominator. Ingestion does
not check the manifest against source. Run `hale verify` with
`--lean-check` for freshness and `--check-lean` for kernel checking of
the original package.

### Streaming verification of closed audit projections

`--verify-architecture APP ROOT -o DIR` accepts only the canonical
unfolded, single-root audit fragment. Both passes over the dump must
match by digest. Every declaration must be reachable, all declaration
references resolved, the binding witnesses valid and all five trust
effects absent. Compute the same ownership quotient as ingestion.
Compare the source bytes with canonical emission in order and parse
the actual bytes with the Hale parser and one shared effect table.
Check every typed method shape, branch, argument, statement and proof
receiver, owner, parameter initializer, group, law and entry point.
A discrepancy prevents certification. This is a closed grammar with
direct calls and no bus, adapters or carried dispatch. Whole-seed
elaboration of arbitrary programs is outside this mode.

The package contains the compiler's embedded HaleCore and the
complete lower rows read by these laws. Method ordinals are `3*d`,
`3*d+1`, `3*d+2` for declaration, statement and proof methods of
declaration `d`. Empty relations have no method. Free ordinals are
`3*n` for the headline and `3*n+1` for main. The source-to-model map
renumbers functions injectively by ordinal and owner layer. A
membership carries both. Free functions have rank one above the
maximum. Direct sites include the two entry calls, each nonempty
relation's dispatch and every distinct use in each relation.
The target layer and the nonnegative source minus target layer
accompany each endpoint pair. Cross-owner calls must strictly descend
between theories. No site is removed by the rank check. The only direct
effect label in an accepted source is main's allocation.

`Data.lean` holds ordered lists of base64url digits. Each natural
uses five payload bits per character in little-endian order, with bit
five marking continuation. Each block ends after 8192 complete rows or
at table end. The three tables carry (locus, layer), (method, owner,
layer) and (caller, callee, target layer, layer difference). File
comparison enforces the exact encoding, including block boundaries.
Lean decodes every block and proves the complete direct-call derivation
using HaleCore. A path induction establishes non-increasing rank for
arbitrary path lengths, including paths crossing blocks or cycles.
The package checks all upward exclusions, all trust exclusions, the
horizon mask and sealing, with execution consequences for every
reachability exclusion over programs with this lower relation.
No independent list of selected proof roots, reachability slice,
execution-size cutoff or native decision oracle is used.

`--check-architecture DIR APP ROOT` regenerates these sources, checks
every expected file and the manifest, and compiles the fresh sources
only. Extra files do not participate. The source correspondence check
and kernel checks are separate obligations. The claim concerns the
architecture of a supplied graph. The validity of Lean declarations
and the extraction provenance require independent evidence.

### Determinism

- **The program's fields and the toolchain's.** Every top-level field of
  `MANIFEST.json` but `toolchain` is a function of the program's own
  inputs: its sources, the model derived from them (with the stdlib
  bodies it absorbs), its law, and HaleCore. The `toolchain` object
  names the compiler that wrote the package (`compiler`, the pinned
  `lean` toolchain) and `inputs_digest`, the digest of everything that
  compiler's analysis took in — the whole bundled stdlib source among
  it — which moves with every toolchain change whether or not the
  program's model does. `--check-lean` binds a package to its program
  through all three identities, `inputs_digest` included, so a package
  another compiler wrote is refused and regenerated; `--lean-check` and
  the committed-emission tests compare the manifest less `toolchain`,
  so a change to a stdlib file a program never uses leaves its committed
  package a fresh emission (`lean_verify.rs`:
  `a_toolchain_change_leaves_the_emission_fresh_and_only_the_program_binding_moves`).
- **Order.** Every table of `Model.lean` is in the canonical model's
  order, or sorted by its fields where the projection derives it
  (edges, endpoints, registrations). Law rows keep their artifact
  ordinal. Two emissions of one program under one compiler are
  byte-identical, and `--lean-check` is that statement as a gate.
- **Names.** A row is named by its sort and its index in the model's
  own table (`L_fn_3`, `L_topic_1`, written as the bare index in Lean
  with the name in a comment). Display spelling appears in comments
  only. No name depends on a path, a time, a host or a hash map's
  order.
- **Versions.** `core_version` is the digest of the embedded
  HaleCore. HaleCore's `analysisSemanticsVersion` names the
  `ANALYSIS_SEMANTICS_VERSION` its denotation was written against;
  the emitter refuses to write a package when the compiler's constant
  differs, and the two move in one change
  (`lean::tests::halecore_names_this_compilers_semantics_version`).
- **Toolchain.** One `lean-toolchain` per hale release, under
  `lean/HaleCore`; the package copies it, and `--check-lean` runs
  `lake` from `PATH` or `~/.elan/bin`.

### The projection

HaleCore's `Model` states what the certified families read, every row
a row of the canonical model by index (an effect-class atom by its index
in the manifest's `atoms` table, which lists each spelling once):

| table | rows | from |
|---|---|---|
| `edges` | `⟨kind, src fn, dst fn, topic?⟩` | every `calls` row at set grain; a `bus` hop for each publish row and subscribe row whose subjects can overlap, carrying the publish's declared topic; a `bus` hop from a publish (the program's, or an absorbed interior's, from the function that entered it) to the `send` of every adapter a main binds its wire to (GH #2256); for a computed publish inside a stdlib body, bounded by its locus's declared patterns, a `bus` hop from the entering function to every subscription a pattern overlaps and every adapter bound to a subject a pattern admits |
| `groups` | `⟨group, fns, loci⟩` | `group_members`: a locus member expands to its summarized functions (the reachability engine's set) and stands as a locus (the endpoint engine's) |
| `groupDefs` | `⟨group, base, exFns, exLoci⟩` | F.69 set algebra: each group declared `base except { … }`, with its `group_exclusions` rows expanded as members are; the package proves `groups_defined : groupDefsOk model = true` — every such group's `fns` and `loci` are its base's less the exclusions — so the difference is the kernel's to re-check, not the compiler's to assert |
| `publishersAt` / `subscribersAt` | `⟨topic, locus⟩` | Named `declares_publish` rows and named `subscribes` rows through the handler's locus (`member_of`). |
| `literalPublishers` / `literalSubscribers` | `⟨topic, locus⟩` | Route membership of literal ends whose wire has a declared topic. These contribute to `routesOf` alone. A literal address supplies no named endpoint, seed coverage or topic count. |
| `registrations` | `⟨topic, locus, instance, filter⟩` | for each keyed topic, each covering subscription, each arranged instance of its locus: `any`, `keys [k]` (a literal, or a replica filter's instance index) or `fallback` |
| `routes` | `⟨topic, swallow, shedding, discarding⟩` | `route_loss::judge`'s three findings: `on_unmatched: swallow`, subscribers that shed, sends that may discard |
| `sealed` | `locus` | the loci declared `@sealed` |
| `listens` | `⟨owner, loopback⟩` | every `listens` row (F.69, GH #2227): its owner, `.fn f` or `.locus l`, and whether its address is a constant in the loopback class — an address the compiler could not read is stated `false`, so nothing is proved about it |
| `builds` | `⟨owner, ty, interior, fields, param⟩` | every `builds` row (F.69, GH #2224): its owner, the type it builds by the manifest's `types` table (`none` for one the compiler could not resolve), whether that type is a standard-library locus (an interior), the fields it sets by the manifest's `fields` table, and for a row in a locus param's default that param |
| `locusBuilds` | `⟨src, locus, supplied⟩` | every program locus evaluating an owner's code builds — a literal in a function's body or a locus's rows, or transitively one in a default such a build evaluates — with the params the literal supplies |
| `runs` | `⟨src, fn, param⟩` | what evaluating an owner runs beyond its call edges: the hooks building a locus runs (`birth`, `run`, `drain`, `dissolve`), and the functions an evaluated default calls, with the locus param whose default calls it |
| `stdTypes` | `ty` | the types of the type table that are the standard library's: the ones an interior can build |
| `fnodes` | `⟨id, kind, holds, read, site, input, ret, result⟩` | every `flow_nodes` row (F.69, GH #2226), stated for a package with a `forbid flows` law: its index, its kind (`.value` — a parameter, `self`, a call's value, a field read, a literal —, `.arg` — an argument or a receiver —, `.ret`, `.store`), the named types it holds by the `types` table (`none` when the checker left it untyped), a read of a field the `fields` table names (the receiver's type, `none` when untyped, and the field), and the call input (`(site, i + 1)` for argument `i`, `(site, 0)` for the receiver), function input (`(fn, i + 1)` for parameter `i`, `(fn, 0)` for `self`), function return or call value it is |
| `fedges` | `(from, to)` | every `flow_edges` row: an explicit dependence within one declaration |
| `fcalls` | `⟨site, callee⟩` | every `flow_calls` row, a call site by its index among the distinct (owner, call) pairs: `.fn f`, `.outside path` (a standard-library or builtin path, by its segments) or `.unknown` |
| `sys` | `{ vars, steps }`, each step `⟨row, guard, effect, teardown⟩` | the transition system (§ The transition system), stated for a package with a temporal law: its counter count (`MANIFEST.json` `counters` spells each), and every step — the transition row it is, its guard's atoms `⟨[(counter, c), …], k⟩`, each counter's move `⟨counter, lo, hi⟩` (`hi` `none` unbounded), and whether it is a teardown or one of its sends |
| `phaseOf` | `⟨fn, phase⟩` | `phase_of`: the hook or method phase a function's body belongs to |
| `directEffects` | `⟨fn, atoms⟩` | `Function.direct_effects`: the classes a function performs or declares itself, its callees' left out. It is what the judgment tests an `effects(…)` destination against (package schema 13; until then the table was `labels`, the author-declared classes alone, and Lean accepted the claim over a function that performs a built-in class) |
| `attribution` | `⟨fn, classes⟩` | `Function.attribution`: the built-in classes a function directly performs an operation of |
| `userClassed` | `fn` | `Function.carries_user_class`: an author-written user class on the function |
| `placements` | `⟨instance, locus, domain⟩` | `realizes` joined with `placed_in`: every placed instance and its execution domain |
| `seedTopics` | `⟨seed, topic⟩` | `declared_in`: the topics an imported seed declares |
| `fnPublishes` | `⟨fn, topic⟩` | `publishes` rows with a resolvable topic, at function grain |
| `effects` | `⟨fn, atoms⟩` | `effects_of`: the known lower bound of a function's derived effect classes, as atoms |
| `walk` | `⟨vertex, atoms, events⟩` | the graph `judge_bound` walks: every user function, and every interior node of an absorbed stdlib body or a locus build, by `functions.length + its offset`; its carried atoms; its successor events — `call to inLoop group?` (a direct call by its site, an absorbed entry, a delivery to a stdlib subscriber), `publish takers inLoop` (the handlers and bound adapter sends that take it), or `hole` (an unfollowable call, a computed subject, a truncated interior) |
| `locusSubjects` | `⟨locus, subject⟩` | the wire subject of every subscription a locus's functions hold (a bound adapter's `send` as a subscription of its locus) |
| `upstream` | `⟨locus, src⟩` | a publish (the program's, or an absorbed interior's) that `may_deliver` into one of `locus`'s subscriptions is made by a function `src` owns, or by one such a function transitively calls |

The claims and their denotations (HaleCore/Claim.lean); `roots s during`
is the source group's functions, narrowed by `phaseOf` when the claim
says `during`:

| claim | `holds` | certificate | `check` |
|---|---|---|---|
| `forbidReaches s d via avoid during` | no unmasked root of `s` reaches a member of `d` in zero or more selected steps (`Reach`) outside `avoid` | `closure S` | `S` holds every one-step target of an unmasked root and is closed under steps. Both the unmasked roots and `S` miss `d` |
| `forbidReachesEffects s atoms via avoid during` | no unmasked root reaches a function performing or declaring a selected atom (`directEffects`) in zero or more such steps | `closure S` | same closure check. Neither the unmasked roots nor `S` carry a selected atom |
| `onlyEdges s d grants` | every edge from `s` to `d` is a granted bus hop | — | the edges, checked |
| `requireEndpoint p g t` | a locus of `g` is at that end of `t` | `witness l` | `l ∈ g ∧ l` at that end |
| `count p t ⋈ n` | the distinct loci at that end of `t`, compared | `rows loci` | the enumeration equals the model's and compares |
| `coverKeys t lo hi g` | every key in `lo..=hi` has exactly one recipient instance in `g` (`key_routing::recipients`'s rule: unfiltered, then listed, then fallback when no filter of any registration takes the key) | — | each key's recipients, computed from the registrations, number one |
| `noSilentLoss t` | `t`'s route is stated and neither swallows, sheds nor discards | — | the route's row exists and is lossless |
| `noSilentLossGroup g` | `g` has a route, and every route of `g` (a topic a locus of `g` publishes or subscribes, or a function of `g` publishes: `routesOf`) is stated and lossless | — | the routes' rows exist and are lossless. The emitter compares `route_loss::group_routes`'s wire subjects with the stated routes first: a route that is a literal wire subject no topic declares has no row at topic grain, and the row is `not_emitted` rather than proved over the routes that exist |
| `requireSealed g` | every locus of `g` is in `sealed` | — | the group's loci |
| `requireListens g cls` | every listener a member of `g` owns (`listensOf`: a `.fn` owner among the group's functions, a `.locus` owner among its loci) is admitted by the class | — | the group's listener rows |
| `forbidBuilds g ty fields` | every row of a locus of `g`, and every row a build of its evaluates, is clean; and for every function `b` the construction walk reaches from `buildRoots g` (`g`'s functions and what its loci run; `BReach`: a `calls` edge, or `runTargets`: a run row of `b`, or of a locus `b` builds, under the params supplied), every row of `b`, and every row a build of `b`'s evaluates (`cleanBuilt`: all but those in the default of a supplied param), is clean — a row is clean when it builds a known type other than `ty` that is not an interior able to build `ty` (`stdTypes`), or sets none of `fields` | `closure S` | `S` holds the roots and is closed under `bstepTargets`; every row of the group's loci, of a member of `S` and of a locus a member builds is clean |
| `forbidFlows ty field g mods` | there is a summary relation `R` — covering every input (`inputOf f i`) whose function's return (`retOf f`) it reaches by `SReach` (`FStep`: an `fedges` edge, or a call's value from an argument whose input a callee `.fn f` returns under `R`) — under which no value the sources reach is `bad`: `FUp` (from a source, along steps, and from a function's return to every call of it) or `FDown` (into a callee's input from an argument reached either way, and along steps); a source is `FNode.source` — for a field, a read of it on a receiver of `ty` or an untyped one, or an `.arg` holding `ty` (or untyped) at a sink or a call that leaves the program; for a whole type, a `.value` holding `ty` (or untyped), or such an `.arg` at a sink — and `bad` is a `.store`, or an `.arg` of a sink (`sinkSite`: a callee among `g`'s functions, or `.outside` under one of `mods`) or of a call with an `.unknown` callee. Clean under some summarizing `R` is clean under the least, the program's own: the taint grows with `R` | `flows R C U D` | every input is in `R` or has a set in `C` that holds it, is closed under `fstepTargets` and lacks the function's return; `U` holds every source and is closed under steps and `retTargets`; `D` holds what an argument of `U` or `D` enters and is closed under steps; nothing in `U` or `D` is `bad` |
| `always facts` | every fact (`Lin.holds`: `Σ c·x + k ≥ 0`, over the counters) holds at every state `Sys.Reach` reaches from `State.zero` by steps whose guards hold and whose counters move within their bounds | `always ⟨inv, steps⟩ impl` | each invariant fact holds at `State.zero`; for each step and fact, an `FCert` that the invariant and the step's guard give the fact shifted by the least the step moves it (`Lin.shift`, `none` when unbounded below); an `FCert` per claim fact from the invariant |
| `before e₁ e₂` | at every reachable state, `e₂ ≥ 1` gives `e₁ ≥ 1` | `before ⟨inv, steps⟩ c` | the invariant as above, and `c`: the invariant and `−e₁ ≥ 0` give `−e₂ ≥ 0` |
| `apart as bs` | no reachable state has a step of `as` and a step of `bs` (indexes into `sys.steps`) both enabled | `apart ⟨inv, steps⟩ cs` | the invariant as above, and for each pair, in order, an `FCert` that the invariant and both guards give `−1 ≥ 0` |
| `eventually facts G born` | from every state `Sys.Reach` reaches at which the `born` facts hold (each locus of the static tower has all its instances born, nothing is torn down), every `Sys.Run` (a sequence of steps, none a teardown, that at a state where none can fire — `Sys.Halted` — stays there) that is `Sys.Fair` to the steps `G` (each step of `G`, no teardown, that can fire at every state from some point on is taken at some point after it) reaches a state where every fact holds | `eventually ⟨V, inv, keep, vnn, mono, help⟩` | `inv` is an `InvCert`; every step a run takes keeps the `born` facts; `inv` gives `V ≥ 0`; every step a run takes raises `V` by at most zero (`Lin.rise`), or the invariant, the `born` facts and its guard contradict; per fact, a step of `G`, no teardown and fireable wherever enabled (`Transition.fireable`), whose rise is at most `−1`, whose guard follows from the invariant, the `born` facts and the fact's failure (`Lin.fails`), and whose guard every other step a run takes keeps |
| `conserves C G` | every step of `G` (by index) taken from a reachable state leaves `C` where it was | `conserves inv cs` | `inv` is an `InvCert`; per step of `G`, either its least and most moves of `C` are both zero, or an `FCert` that the invariant and its guard give `−1 ≥ 0` |
| `requireAttributed c` | every function whose `attribution` names `c` is in `userClassed` | — | the attribution rows |
| `separateDomains a b` | no placed instance of a locus of `a` shares a domain with a placed instance of a locus of `b` (`placedOf`; an instance selected by both collides with itself) | — | the placement rows, pairwise |
| `coverSeed s g` | every topic of seed `s` (`seedTopicsOf`) has a subscriber among `g`'s loci | `coverWitness [(topic, locus)]` | each topic's witness is in `g` and subscribes it |
| `bound g atoms limit` | there is a weight table over the vertices the walk reaches from `g`'s functions that solves the site-count equations — a vertex weighs what it carries (one if an atom of the class) plus its successors' weights, summed, except that the alternatives of one dispatch site contribute their maximum; no reachable vertex has a hole; a successor reached inside a loop weighs nothing — under which every root weighs at most `limit` (`foldOk`) | `fold [(vertex, weight)]` | the table is such a solution and bounds the roots |
| `causes root allowed` | every handler a publish reachable from `root` (zero or more calls and deliveries) delivers to has `effectsOf` inside `allowed` | `closure S` | `S` is closed from `root`; every delivery from `root` or `S` lands on a handler whose effects are allowed |
| `depends l declared` | every subject a locus upstream of `l` subscribes (`Up`, `l` itself included) is declared | `loci S` | `S` holds `l`, is closed under `upstream`, and its loci subscribe only declared subjects |

**What `bound`'s denotation says.** The site-count equations have a
least solution over the naturals extended with infinity, and it is the
number of carrier sites one invocation can run through: infinite when a
carrier repeats (a recursion or a loop that carries a site), a hole
(the walk cannot follow), or a dispatch alternative the walk never
settles. Any finite solution is at least that least one, so a root
weighing at most `N` under some solution runs through at most `N`
sites. The theorem states the existence of the solution the compiler
found; that the least solution is what an execution runs through is
the operational statement the pipeline's last phase makes.

**What `forbidFlows`' denotation says.** A summary relation states which
function inputs a return depends on; the program's own is the least one
closed under the bodies' steps (`Summarizes`), and the taint a source
spreads (`FUp`, `FDown`) only grows with the relation, so the law clean
under some summarizing relation the certificate names is clean under the
least. The certificate re-checks its relation by a closed set for every
input it leaves out — a set holding the input, closed under steps, without
the function's return — so a relation the compiler computed too small is
refused, never trusted.

**What the temporal claims' certificates say.** An `FCert` `⟨κ, λ⟩` for
hypotheses `hᵢ` and a target `t` checks, over dense coefficient lists
(one entry per counter, so a counter named twice is summed once), that
`κ·t − Σ λᵢ·hᵢ` has every coefficient non-negative and a constant above
`−κ`; counters are naturals, so where the hypotheses hold `κ·t` exceeds
`−κ`: `t ≥ 0` when `κ > 0`, and no such state when `κ = 0`
(`FCert.sound`). An invariant whose facts hold at the start and whose
every step has its certificates holds at every reachable state
(`InvCert.sound`, by induction on `Sys.Reach`); the claim follows by its
own certificates. The compiler finds the multipliers by Fourier–Motzkin
elimination (complete over the rationals; integer reasoning beyond the
final rounding is not attempted, and such a fact is reported unshown),
and the kernel only checks them.

**What `eventually`'s certificate says.** `checkEventually_sound`: take a
fair run from a reachable state where the `born` facts hold, and suppose
no state of it satisfies the claim. Every state of the run is reachable,
so the invariant holds there, and so do the `born` facts (every step a
run takes keeps them); the ranking is a natural number there and never
rises. At any point some fact fails, so its helpful step is enabled —
and can fire there, for the check requires its guard to cover each of
its negative moves (`Transition.fireable`) — so the run cannot have
stopped there; no other step disables it, so it stays enabled until it
is taken, and fairness takes it: the ranking falls. A natural number that never rises
and falls infinitely often is impossible (`no_infinite_descent`). A run
is `Sys.Run`: each step a step of the system and no teardown, or, at a
state where none can fire (`Sys.Halted`), the state again — so a system
whose executions end is not read vacuously, and HaleCore proves as much
(`stop_not_eventually`: a one-step system that stops still owing its goal
fails the property). The fairness is weak and per step: the runtime does not starve a handler
that has work; nothing is assumed of a handler the claim's `fair(G)` does
not name. `checkConserves_sound` is direct: a step's least and most moves
of `C` bound its change.

For `forbid reaches` with a standard library module as a gate or
destination, or an effect destination reached through a library body or
a locus construction, the package can state an expanded slice. Its
vertex numbering follows `walk`. Separate call sites have separate
interior vertices. The judgment supplies the selected calls and
deliveries of every visited vertex before masking. This includes
library callbacks, subscriptions, adapter bindings and deliveries of
computed publishes with a known envelope. Only a complete, certified
walk can supply such a slice. The roots must match the source group
and phase. Every unmasked target must have a complete row.

The slice keeps all destination module members, including unreachable
occurrences. It states module membership at the avoided boundary and
direct effect atoms for the interior vertices. Lean checks the same reachability
claim over this model. Every nonempty path must have a last edge.
`HaleExpanded.sound` therefore checks all selected, unmasked incoming
edges for forbidden destinations. It separately tests the unmasked
roots for destination membership or direct effects. This stronger sufficient condition
allows a linear scan of the incoming edges for each forbidden label,
without elaborating a list of all reachable vertices.

For an execution reading, the lower rows still derive the contracted
graph. A library call may hide a gate on a path to a subscriber. It
would be unsound to transfer an exclusion from the detailed graph to
that contracted delivery without checking the shortcut.

With `--lean-derive`, the compiler proposes a closure on the union of
the contracted edges and this slice's edges. The kernel checks the
same law over that union with the slice's groups and direct effects,
including the labels on library occurrences. It also checks equality
of the phase-selected source lists. `Execution.visible_reach` maps a
selected, unmasked frame history into this union using the derived
edges. It then appends any selected path in the detailed projection.
Both parts may have length zero. The frame can be running or retained
as the sender of a queued message.

For a group exclusion, `c_<ordinal>_runs` rules out destination
membership at every such endpoint. For an effect exclusion, that
endpoint carries none of the forbidden atoms. The statement covers the
frames of `Exec` and paths present in the projected slice. Extraction
of the library interiors, their labels and their correspondence to
library execution remain trusted. The extra certificate is checked in
`c_<ordinal>_combined`. A reachable forbidden endpoint in the union or
a combined closure above `--lean-runs-budget` leaves the original
model theorem intact and records a reason in `derivation.runs_skipped`.

A certified row outside this projection — a group with a stdlib-module
selector in an unsupported position, a `cover keys` without `in LO..=HI`
or over non-integer keys, a subscription with a filter the model does
not resolve, the built-in `@budget` dimensions (`alloc_per_call`,
`block_points`, `publish`, `stack_bytes`), and a `bound` or a `forbid
flows` an imported main's world owns (the projection states the closing
program's walk and graphs whole) — is `not_emitted` with its reason. The emitter
checks every certificate it writes as `check` will; a certified row the
projection cannot certify (its edge set is wider than the judgment's)
is likewise not emitted and names why, so a theorem is never written
that the kernel would refuse for a reason other than a soundness bug.

What the denotations do not say, and the judgment does: the judgment
walks the stdlib bodies and locus builds a function enters and judges
them as vertices; a `forbidReaches` theorem is about the projection's
edges, every `calls` row and every overlapping publish–subscribe pair
of the program's own functions. The projection's fidelity to the
derivation is what § The reference derivation checks for the edges and
the bus-side tables, and what the trusted base still carries for the
rest.

### Outcomes

| compiler | Lean | report |
|---|---|---|
| certified | proved | `ok: <dir> — Lean checked N theorem(s)` |
| certified | refused | `<src>:<line>:<col>: claim `name` (law ordinal n): the compiler certified it and Lean refused certificate n — a soundness bug …`, exit 1 |
| certified | out of budget | `<src>:<line>:<col>: claim `name` …: Lean ran out of a resource before it finished checking certificate n — not a refusal and not a proof`, exit 1. The elaborator's recursion depth, the kernel's deterministic timeout and heartbeats are resource limits: nothing was evaluated to `false`, so this is never reported as a soundness bug, and the remedy is a smaller certificate (a model slice, a reshaped family), never a raised limit in the package |
| not certified | — | the ordinary refusal at the claim's line; `not_emitted` in the manifest; no theorem |
| any | the package does not build for another reason | `--check-lean: the generated package did not build: …`, exit 1 |
| any | `lake` missing | named, exit 2 |

Before any of these, `--check-lean` binds the package to the program it
is given: the manifest's `shape_hash`, `law_digest` and `inputs_digest`
must be the program's now, or the package was emitted from another
program (or this one before its claims changed) and is refused with
both sets of identities, exit 1 — a green build of someone else's
theorems is attributed to no one. The proof term is `check_sound …
(by decide +kernel)`: the kernel evaluates `check` on the stated rows,
and the elaborator builds no decision term of its own (which grew with
every key and edge and reached its recursion limit at a few hundred).
A `cover keys` claim's certificate is the stated rows: the kernel
computes each key's recipients from the registrations, linear in the
keys for a bounded registration count (4096 keys over one registration
check in about a second; the per-key recipient list the first slice
emitted made the check quadratic, 13 s at 512 keys and the kernel's
deterministic timeout at 4096). The cost is still the keys times the
registrations of the topic; a topic with thousands of both is the next
shape to reshape, and `crates/hale-cli/tests/lean_verify.rs` pins the
4096-key build under a budget so a regression toward quadratic is
caught.

### Slices

Each theorem is proved over a slice of the model, `model_<ordinal>`: the
shared tables stated once in `model`, and the rows its claim can look at
added — for `forbid reaches` and `causes` every edge whose source is a
root or in the certificate's closure, for `only edges` every edge whose
source is in the source group, for `bound` every walked vertex the
weight table names, for `depends` every upstream row of a locus the
closure names; a claim that reads no such table is proved over `model`.
`HaleCore.Slice` proves once, for each family, that a claim holding on
such a slice holds on the whole (`holds_of_slice_forbidReaches`,
`…_forbidReachesEffects`, `…_onlyEdges`, `…_causes`, `…_bound`,
`…_depends`), given that the slice keeps every row its rule names
(`EdgeSlice`, `WalkSlice`, `UpSlice`). The kernel then evaluates a
reachability certificate against the edges of the roots' reach instead
of the whole program's — a DNA tree's package states some sixteen
thousand call edges, and a closure of a few hundred vertices over them
exhausted the kernel's budget; over its slice it checks in seconds. The
manifest names each theorem's model and the rule its slice kept rows
by. That the emitted slice keeps what the rule names is a fact about the
projection, which the trusted base carries; the lemma takes it as its
hypothesis — except for a `forbid reaches` theorem a package reads over
the executions, whose `sliceOk` the kernel decides (§ The semantics).

### The lowering round-trip

The operands a package states — the indices the lowering serializes into
`Claims.lean`, never the law row read again — are spelled back as a Hale
law through the display tables they index (`hale_model::claim_form`, the
one spelling of every form) and compared with the law row's own stated
form (`ClaimRow::claims_form`). An index no table entry resolves (an
atom past the atom table, a group the model lacks), or a spelling that
differs, is `not_emitted` under the reason `lowering round-trip`: the
lowering picked an operand the row does not name, and no theorem is
written about it. Every class a law names (`require attributed(all C)`,
`effects(C)`) has an atom of its own in the table, so two claims over two
classes are never one proposition. This is the first step of
proving the pipeline (RFC #2332 P6): it takes the emitter's operand
resolution out of what is trusted, leaving the derivation and the
projection of its rows.

### The reference derivation

A package emitted with `hale verify --lean <dir> --lean-derive` states,
in `Lower.lean`, the **lower rows** the model's bus-side relations and
its call graph are derived from, and proves, in `Derivation.lean`, that
what the model states is what HaleCore derives from them (RFC #2332 P6
step 3, LN5a; `HaleCore.Lower`, `HaleCore.Derive`, package schema 11):

```text
theorem derivation_checked : derivationOk lower full = true := by decide +kernel
```

`full` is the package's `model` with every edge stated (the shared
`model` states none; each theorem's slice states its own). `lower` is:

| table | rows | from |
|---|---|---|
| `subjects` | `(subject, ⟨segs, rest, wild⟩)` | every wire subject of the model as a pattern: its dot-separated segments, whether it is `root.**` (or `**`), and whether its text holds a `*` at all — the three facts `hale_model::wildcard_match`, `subjects_can_overlap` and `BoundSend::takes` read of the text |
| `topics` | `⟨topic, subject, swallow⟩` | the topic table: each topic's wire and whether a keyed topic swallows an unmatched key |
| `callSites` | `⟨owner, callee⟩` | every `flow_calls` row (`expression_typing`'s typed call sites, the callee as the checker resolved it) between two functions of the program whose site resolved to one callee |
| `carried` | `⟨owner, callee⟩` | the stated call edges the derivation **carries, not re-derives**: a dispatch through an interface (the checker fans a site out to the conformers its structural check finds; the compiler narrows the set by what the slot stores, GH #540, and widens it to conformance by name and arity), and a call a standard-library body makes or receives (the data-dependence walk does not enter the stdlib's merged bodies, and reads a call into one as a call outside the program). The manifest counts both classes |
| `sends` | `⟨owner, subject, topic, discard⟩` | every `publishes` row at site grain: the wire it names, the topic it names (`none` for a literal wire), whether its disposition may discard |
| `subs` | `⟨handler, subject, topic, shed⟩` | every `subscribes` row at site grain |
| `bindings` | `⟨wire, subject?, send⟩` | every adapter a main binds (GH #2256): the wire as a pattern, its subject-table row when a site names it, the adapter's `send` |
| `absorbedSends` / `absorbedHoles` | `⟨from, wire, topic⟩` / `⟨from, patterns⟩` | the publishes inside the absorbed standard-library bodies, charged to the function that entered them: a known wire with its declared topic, or a computed subject bounded by the locus's patterns |
| `memberOf` | `(fn, locus)` | `member_of` |

From these `HaleCore.Derive` defines the relations once more, as the
projection table above describes them, and `derivationOk` compares:

- `edges`: `derivedCalls` (every call site and carried call, at set
  grain) and `derivedBus` (a hop from each send to each subscription
  whose pattern **overlaps** its own — `Pattern.overlaps`, the Lean
  statement of `subjects_can_overlap`: two `**` patterns when one root
  is a prefix of the other, a `**` pattern and a literal when the
  literal lies under it, two literals when equal — carrying
  the sender's optional declared topic, with `none` for a literal.
  The derivation also includes a hop
  from each send and each absorbed send to the `send` of each binding
  that **takes** it, `Binding.takes` as `BoundSend::takes` reads it;
  and, for a computed publish, a hop to every subscription a pattern
  overlaps and every binding a pattern admits). The derived list is
  put in the compiler's order (`canonEdges`: the call sites and the
  carried calls are stated sorted and merged in linear time, the bus
  hops sorted) and compared with `full.edges` for equality.
- `fnPublishes`, `subscribersAt`, `literalSubscribers`, `locusSubjects` as sets, each side
  sorted (`setEq`, a fuelled merge sort the kernel can unfold;
  `List.mergeSort` is well-founded and `decide` cannot).
  Route accounting uses `topicOf` for a send site or literal subscriber,
  falling back to the first topic declared on an equal wire. The
  publisher declaration tables remain compiler inputs to the model.
- `routes`: row for row, one per topic in topic order, the shedding
  subscribers and discarding sends canonical.

`derivationOk_edges` and its siblings state what a passing check means:
every derived row is stated and every stated row is derived.
`Pattern.overlaps_of_matches` is the lemma the semantics will need: two
patterns one subject lies under overlap, so a delivery the runtime makes
is a hop the derivation states. The compiler runs the same comparison
in Rust before it writes the package, and names the rows that differ
under the manifest's `derivation.mismatches` and on stdout; the kernel's
`derivation_checked` is the gate either way, and a refusal of it is
reported by `--check-lean` as a soundness bug in the derivation or the
projection, naming the compiler's own comparison beside Lean's message.
The kernel running out of a resource on it is its own outcome, as for
a certificate.

Off by default. `--lean-derive` states the derivation inside a budget,
`--lean-derive-budget <n>` (default 4096 rows: the stated edges, the
call sites and the send–subscription pairs; `none` for no budget); over
it nothing is stated and the manifest says `derivation: {"skipped":
"over budget …"}`; without the flag the manifest says `derivation:
null`, and `--lean-check` holds a package to the same choice. The
corpus run (below) states it for every program with no budget, which
is where the cost is paid: a DNA tree's package checks in about 85 s
with the derivation against 8–18 s without. The manifest's
`derivation` object carries the theorem's name, the row count, the
carried counts (`dispatch`, `stdlib`, and `dispatch_sites`, the typed
sites that fan out to more than one callee) and the mismatches.

Measured over the corpus (2026-12-11): every program's compiler-side
comparison is empty and its derivation checks; the carried calls are
a DNA tree's six thousand dispatch edges over some twelve hundred
dispatch sites and a hundred stdlib-body calls (thirteen hundred for
`dna/api`, whose generated head calls the api runtime's bodies), and
none for the pilots that touch neither. Re-deriving the carried
classes — the dispatch narrowing from the slot stores and the stdlib
bodies' sites — is the next slice of this phase.

**The differential over generated programs** (RFC #2332 P6 step 5).
`crates/hale-cli/tests/lean_differential.rs` generates random locus
graphs — a forest of loci holding one another, topics each with a
publisher and a subscriber, methods that call a child, publish or
count, handlers likewise — with random claims (`forbid reaches`,
`require subscribes`, `require publishes`, `count publishers`, `count
subscribers`, half of the counts wrong by one), emits each with
`--lean --lean-derive`, and holds three readers to one verdict per
claim: the generator's own oracle over the graph it wrote (a call edge
is a method calling a child's `m`, a bus hop a publish reaching every
handler of a subscribing locus, `reaches` zero or more steps), the
compiler's judgment (a theorem, or `not_emitted` with verdict
`violated`; a hole or a refusal to typecheck fails the cell), and — with
`lake` — the kernel, which proves every certified claim and the
derivation. CI checks ten generated graphs with named endpoints
and two more with literal or wildcard receivers. In the latter graphs
the oracle retains the delivery path and expects zero named subscribers
for the selected topic. The nightly `lean-corpus` workflow checks all
98 graphs with `HALE_MATRIX=full`. A violated claim has no refutation certificate yet: the
kernel confirms only what the compiler certified.

### The semantics

`HaleCore.Semantics` (RFC #2332 P6 step 4, LN5b; package schema 12) is
an operational semantics of the locus graph over the lower rows, and
the **abstraction theorem** that ties a `forbid reaches` verdict to it.
Lowering to LLVM and the C runtime stay outside, as the RFC bounds it.

A program, `Prog`, is its lower rows with the arranged instances and
their tower (`owns`), the lifecycle hooks of each locus and `fn main`,
and the supervision edges (parent locus, child locus, the handler the
parent declares for that child — joined by the `on_failure`
declaration's provenance, so a sibling's handler never stands for
another child's). A configuration is the instances alive — each with
its locus: an arranged instance by its index, a spawned one by a fresh
index — the frames running, and the messages published and not yet
dropped, and the ownership the spawns recorded (the spawning frame's
instance owns the new one; the tower's `owns` covers the arranged ones).
A frame is a function entered on an instance — kept with the locus it
was born as, whatever later occupies its index, and when the frame
starts an instance alive and born as the function's own locus
(`Prog.onReceiver`: a method on an alive instance of its locus, an
adapter's `send` on the adapter's; a free function and `fn main` on
none; which alive instance of the locus receives a call is abstracted,
as the values that select it are) — with its **cause**: a hook the runtime starts or `fn main` (`root`); the frame
whose body's site called it (`call`); the frame whose publish it handles,
with the concrete subject (`deliver`); the frame whose failure it
supervises (`failure`). The steps, `Trans`:

| step | when | what |
|---|---|---|
| birth | an arranged instance not yet alive whose every owned instance is alive (the tower's order: children before parents, spec/semantics.md § Birth order) | alive; a root frame per hook of its locus |
| spawn | a running frame builds any locus under an index no arranged instance holds and no birth of the execution used — a locus built outside the static tower, by a body (`let listener = Listener { }` in a `run`) or a default, any number of times; a spawned identity is allocated once, so its frames and its ownership row keep their ancestry however long they outlive it (an arranged instance may be reborn) | alive, owned by the spawning frame's instance; a root frame per hook of its locus |
| main | `fn main` | a root frame |
| call | a running frame whose function has a call site (direct or carried) to `g` | a `call` frame of `g`, on an alive instance born as `g`'s locus |
| publish | a running frame whose function has a send site whose wire the concrete subject lies under (`Pattern.matches`), or an absorbed publish charged to it | the message queued |
| deliver | a published message, and a subscription whose pattern it lies under on an alive instance of the handler's locus, or an adapter whose bound wire it is (the runtime compares them exactly) | a `deliver` frame of the handler; the message stays published, so every recipient receives its copy |
| drop | a published message | gone |
| finish | a running frame | gone |
| fail | a running frame on an instance `j` born as `l`, and a handler `Handles` it (spec/semantics.md § Failure-traversal flow): an alive instance `k` of the handler's locus that owns `j` and declares a handler for `l` — the frame's own locus, so an index torn down and reused never redirects a failure — or that owns an alive owner above `j` and declares a handler for that owner's locus, the failure having bubbled; never a sibling branch | a `failure` frame of the handler on `k` |
| teardown | an alive instance none of whose owned instances is alive | not alive |

Payload values, keys, the order of a queue and time are abstracted away;
a message is delivered to each recipient any number of times until it
is dropped, which over-approximates the runtime's one copy per
recipient in the direction the theorem is monotone in. `Exec P c` is a
configuration reached from nothing alive, nothing running, nothing
published. Two lemmas say where a step's new frame comes from:
`call_receiver` (a `call` frame's receiver passed `onReceiver` in the
configuration the step left) and `fail_handler` (a `failure` frame's
handler `Handles` the failing frame's instance there). HaleCore holds
executions the semantics must admit — a subscriber built in a `run()`
hears a message its builder published (`demo`); one publish reaches two
arranged instances of one locus (`demo2`); a child's failure reaches its
own owner's handler (`demo3`, `demo5`); a `self.touch()` on the caller's
own instance (`demo4`) — and steps it must refuse: an `Alpha` frame on an
index torn down and reused by a `Beta` never fails into Beta's handler
(`demo3`); a method's frame never starts on a sibling locus's index,
tagged either way (`demo4`); the left branch's worker never fails into
the right branch's handler (`demo5`); a worker spawned where a torn-down
one's index was never reuses it, and the fresh one fails to its own
owner's handler (`demo6`, `born_new`). `WF.failure` keeps the
configuration-free facts (the frame's instance, a declared handler on
its own locus); the ownership and aliveness facts are the steps'.

A frame **carries** a chain from function `a` (`Carries v avoid a fr`):
one or more hops, each a `call` link of a selected kind or a `deliver`
link of a selected kind, none entering an avoided function, the first
from a frame of `a`. A hook's start and a failure handler are roots of
chains, not links: the model's `calls` and bus edges state no edge into
them, and the theorem says so.

**The theorem.** `forbidReaches_semantics`: when the model's edges are
the lower rows' derivation (`derivationOk`, which the package proves),
`(forbidReaches s d v avoid during).holds m` gives that in every
reachable configuration, no running frame of a function of `d` lies
in scope of a root of `s`. Since package schema 14, `InScope` requires an
unmasked root and either that very function or a chain from it.
`inScope_reach` maps the former to `Reach.refl` and the latter through
`carries_reach`. Regenerate earlier packages to get this statement.
Every frame a
reachable configuration runs or queues is well formed (`exec_wf`, by
induction on `Exec`: each link is a site of the program); a well-formed
chain is a path of derived edges — a `call` link is a call site or a
carried call, a `deliver` link a bus hop, because two patterns one
subject lies under overlap (`Pattern.overlaps_of_matches`) and a literal
binding whose wire a subject is takes every well-formed pattern the
subject lies under (`Binding.takes_of_matches`, which is why `Lower.wf`
— every stated pattern's flags agree with its text — is part of
`derivationOk`); and a path of the derived edges is a path of the
model's (`derivationOk_edges`), which the claim's denotation forbids.

**What a `forbid reaches` verdict means**, then: in every execution of
the program's locus graph — instances born in the tower's order, messages
delivered to the subscriptions their subjects lie under and to the
adapters bound to them, handlers and hooks run, failures supervised — no
function of the destination runs as an unmasked source root or at the
end of a selected chain of calls and deliveries from one. Not covered: a chain through a
hook the runtime starts or a failure handler (the model states no such
edge, so a `forbid reaches` says nothing about them), the carried calls
(stated by the compiler, § The reference derivation), and anything the
lowering and the runtime do that this semantics does not — the model of
the runtime is the semantics', and the semantics is what the RFC bounds.

**In a package.** With `--lean-derive`, `Lower.lean` also states `prog`
(the lower rows with the instances, the tower, the hooks and the
supervision edges). For a contracted `forbid reaches` theorem over a
group or effect destination, `Derivation.lean` states `c_<ordinal>_full` — the
theorem lifted from its slice to `full` through `sliceOk`, decided by the
kernel: the slice's edges are the whole's, every edge from an unmasked root
or the closure is kept, and every selected non-avoided edge from an unmasked root or the
closure lands in them (`holds_full_of_slice`), so the slice's fidelity to
the whole model is no longer the trusted base's to carry for these
theorems — and `c_<ordinal>_runs`, its reading over the executions, an
instance of `forbidReaches_semantics` for a group. For an effect
destination, `effects_full` and `effects_runs` in
`lean/Verification/Effects.lean` cover a non-avoided root at zero distance
and every running frame carrying a selected positive path from a root.
The frame's function carries none of the selected atoms.

In schema 15, for either destination, `c_<ordinal>_visible` states the exclusion for
a running frame or a sender still in the queue. The public
`c_<ordinal>_runs` theorem specializes it to the running frames, so
replaying this root checks the queue argument too. The induction in
`Execution.visible_of_running` uses the frame at publication. The
sender can finish while the message remains pending. This lift applies
only to a property of the frame itself. It gives no guarantee about
the current receiver state, delivery time or acknowledgement.

A `forbid reaches` certificate for a group or effects destination can
itself be large before the execution lift. When the slice exceeds 256
edges, `Proofs.lean` checks its closure in blocks of at most 64 edges.
For each edge from a root or closure member, if the edge kind is
selected and the destination is outside the avoidance set, that
destination must be a **closure member**. Membership in the roots alone
would be insufficient. `lean/Verification/Closure.lean` proves
`closedFrom` from these decisions via `mem_stepTargets`, avoiding a
fresh scan of the entire edge list at every vertex. The kernel still
checks the destination exclusion or effect predicate and applies
`check_sound` to the same claim, model and certificate. This check
also applies without `--lean-derive`. Globally absent effects retain
their separate proof from the label rows.

Lifting a short slice can also be expensive. Each retained edge may
occur near the end of the full table. When the slice exceeds 256 edges
or the product of the two edge counts exceeds 65,536, the kernel checks
each of the three `sliceOk` conditions in blocks of at most 64 edges.
For a membership check against a table of `n` edges, each block contains
at most `floor(65536 / max(1, n))` edges, with a minimum of one. A single
lookup can still scan the entire table. Each block has its own proof
and its own elaboration heartbeat budget.
`lean/Verification/Slice.lean` joins each prefix to its entire remainder
and joins the chunks in table order. The result has the original
`sliceOk` type, including the same roots, avoidance set and closure.
The blocks bound the size of each decision. The total work still
includes scanning the opposite table for membership.

The execution budget multiplies the full edge count by the number of
roots and closure members combined (with a minimum multiplier of one).
If the cost exceeds `--lean-runs-budget <n>` (default 1,000,000), the
manifest records the skipped theorem in `derivation.runs_skipped`.
`derivation.runs` names the theorems read. HaleCore checks the generic
theorem whenever it builds, independently of the package.

### Which claims describe executions?

`check_sound` gives `Claim.holds` for the model passed to the checker.
A theorem on a slice needs the corresponding preservation hypotheses
from `HaleCore.Slice` before it can be used on the full model. A full
model also needs a connection to the observations of interest.

| Family | Checked meaning | Further premises for an application |
|---|---|---|
| Group and effect reachability | Paths in the selected graph. The execution theorems above use `derivationOk`. | Source sites, carried calls, masks, phases and effect labels must represent the program. Expanded walks also require the combined closure check above. |
| `only edges`, `causes` | Grants on matching edges and allowed labels on reachable delivery targets. `Language.Observation` lifts both laws to observed frames. | A checked derivation, faithful group membership and complete labels for the effects being ruled out. |
| `depends`, `bound` | Subjects along reflexive upstream paths, observable incoming subjects when checked, and a solution to the site weight equations. | Correct upstream and walk rows, including dispatch alternatives. A bound counts sites under the stated accounting rule. Elapsed time needs a cost model. |
| Endpoints, counts, seed coverage, key coverage | Witnesses and cardinality in the endpoint, topic and registration tables. Key coverage counts registrations and consults out-of-group filters for fallback. | Actual instance population and delivery must respect these tables. |
| Both `no_silent_loss` forms | Lossless route rows, with at least one route for a group, and conditional accounting of queue removals. | The implementation must honor the declared route policy. `Trans.drop` alone gives no delivery guarantee. |
| Sealing, listeners, attribution, domain separation | Structural tests on declarations, bind addresses, classes and placement rows. | Extraction, actual binding and scheduling must respect those rows. |
| Construction and explicit flow exclusions | Closure of the build walk and exclusion of bad dependent nodes under checked call summaries. | Complete build and dependency rows. Implicit flows and timing channels need other observations. |
| `always`, `before`, `concurrent`, `eventually`, `conserves` | Reachable counters, enabled steps, progress and preservation in `Sys`. Progress assumes the stated fairness, birth and teardown conditions. | A simulation of actual events by the projected counter transitions. `Sys` and `Exec` describe different observations. |

`lean/HaleCore/Language/Observation.lean` proves `history_edges` for every
call and delivery in the ancestry of a running frame or queued sender.
The sender may have finished. A failure retains its child's history
without adding a call to the supervisor. `onlyEdges_semantics` proves
that a matching crossing has a model edge and every possible topic
label on such an edge has a grant. A concrete subject need not identify
a unique topic. `causes_semantics` covers delivery by the root itself
or by a sender reached through calls and deliveries. It constrains
the handler's known effect labels. These generic results require
`derivationOk` and the full-model law. With `--lean-derive` the compiler
checks the law again on `full` and emits `c_<ordinal>_runs` using
`Execution.Observes`. This uses the existing ordinal. The grant check
charges one pass over the edges. For `causes` the charge is the
edge count times one plus the closure size. An over-budget check or
a delivery outside the permitted effects leaves the slice theorem
intact and records the missing execution theorem in `runs_skipped`.

With `--lean-derive`, a `depends` declaration also admits a direct
execution check. Starting with every function assigned to the locus,
the compiler closes a set of functions backwards over calls and bus
edges. This includes carried calls and helpers with no declaring locus.
The kernel checks the roots, all incoming edges and all relevant
subscriptions on the lower tables. A literal adapter needs a declared
pattern matching its wire. The result, `Execution.Ingress`, covers
each concrete subject in the call and delivery ancestry of a visible
frame on the locus. Supervision starts a separate chain. The additional
check can fail even if the structural upstream slice passed. It charges
the number of edge, membership, subscription and binding rows times
the combined size of the closure and declaration (at least one),
plus the product of binding, declaration and pattern counts.

For either `no_silent_loss` form, `Execution.Delivery` checks the claim
on the complete route table and verifies that topic identifiers select
unique rows. For a group the route set must be nonempty. The kernel
derives the absence of three permissions for each claimed route. A
matching message cannot be swallowed, its sender has no discard
permission at a send site on that subject, and no matching subscriber
can shed it. The overlap proof uses the concrete subject, including
wildcard matches. This check charges the topic count times the sum of
the topic, route, send and subscription counts.

`Execution.Journal` annotates an arbitrary finite execution of `Trans`
from the initial configuration. It counts copies separately by frame
and concrete wire subject. A delivery leaves the copy pending. A drop
removes one copy. The runtime must faithfully attribute copies to the
observed route and label each removal with any actual completion or
reported failure. `Journal.honors` permits a removal without such a
report only under one of the declared loss permissions. Under this
contract, the number posted equals the number still pending plus
completed and failed removals. An unreported drop can be a valid
`Trans` step and violate the contract. The equality implies neither
eventual delivery nor successful receipt by each subscriber. It says
nothing about attempts before enqueueing. The execution row records
`loss_permissions`, `balance` and `requires` separately.

For all three declarations, the execution theorem is `c_<ordinal>_runs`.
An over-budget check goes in `derivation.runs_skipped` without removing
the underlying structural law.

The separate term statements described above have their own domains.
Return, state and history proofs quantify over the projected functions,
writes or histories. Progress, control traces and costs are relative to
the stated control and cost abstractions. A missing source projection,
external contract or machine correspondence remains a separate
obligation even when the model theorem checks.

### The corpus run

`scripts/lean-corpus.sh` emits and checks the package of every program
in the corpus that declares a claim: the example fixtures and the
Hale-language tests with a `claims { }` block, the pilots, DNA's law
fixtures that pass, and the DNA trees `hale verify` holds clean
(`dna/host`, `dna/operations`, `dna/api`; `dna/core` carries a deferred
advisory the verify gate refuses). It runs nightly as the `lean-corpus`
workflow, under `LEAN_CORPUS_STRICT=1`, and on a pull request that
changes the gate itself (the script, the workflow, HaleCore, the
emitter). Every package is emitted with `--lean-derive
--lean-derive-budget none` (`LEAN_CORPUS_DERIVE=0` turns it off), so
the kernel also re-derives each program's relations from its lower
rows, and a `derivation_checked` the kernel refuses is counted as
`REFUSED`; the workflow then runs the differential over generated
programs in full. Its outcomes per program: `ok`, `REFUSED` (a certified claim
Lean refused — a soundness bug; the run fails), `EXHAUSTED` (a
certificate the kernel ran out of budget on — neither a refusal nor a
proof; fatal under `LEAN_CORPUS_STRICT=1`, counted otherwise), `FAIL`
(the package did not build for another reason) and `skip` (the
program's own law refused a claim and no package was written). Measured
with every theorem over its slice: fifteen programs emit and check, a
DNA tree's in 8–18 s, the whole corpus in about two and a half minutes,
nothing exhausted (the unsliced reachability certificate of
`editor_confined_pass`'s `editors_never_learn`, over sixteen thousand
edges, did).

### The pilots

`tests/lean/pilot/pilot.hl` (eight claims over a sharded shop) and its
committed package `pilot.lean/`; `broken.hl`, the same program with the
gateway reaching the treasury; `families.hl` (seven claims: `require
sealed`, `require attributed`, `require separate_domains`, `cover topic
in seed`, `forbid reaches … during birth`, an `effects(…)` destination,
`require no_silent_loss(all G)`) with its committed `families.lean/`;
`wide.hl`, a 4096-key `cover keys`; `annotations.hl` (two `bound` claims
over the walked graph, an `@effects(causes: …)` and an `@effects(depends:
…)`) with its committed `annotations.lean/`; `sets.hl` (groups declared
as differences, one written inline) with its committed `sets.lean/`;
`listens.hl` (GH #2227's two laws over a literal host, a `const` host,
a Unix socket path and members that listen nowhere) with its committed
`listens.lean/`; `builds.hl` (GH #2224's two laws — a hosted fetch that
reaches its reader through a callee and sets no credential, a vault named
by one body — and a law over a standard-library type nothing builds) with
its committed `builds.lean/`; `flows.hl` (GH #2226's two laws — a prompt
kept off the stream, a credential kept out of log lines, the second's
sinks a standard-library module — a tagger handed the model and never
the prompt, and nothing of a credential on the stream) with its committed
`flows.lean/`; `protocol.hl` (LN4's safety claims over a request/reply
protocol: no reply without a request through a stated invariant, the
birth order, a reply delivered only after a request, and a `forbid
concurrent`) with its committed `protocol.lean/`, whose forged invariant
Lean refuses; `progress.hl` (LN4's progress and conservation: two queues
that empty under fairness, each through a ranking, and a relay that
conserves the jobs and dones in flight) with its committed
`progress.lean/`, whose forged ranking Lean refuses. `crates/hale-cli/tests/lean_verify.rs`
emits the packages, holds the committed ones to a fresh emission,
refuses a hand edit through both gates, holds the broken variant to its
refusal at the `isolated` claim's line with no theorem for it, and —
where `lake` is installed — builds each package (about three seconds),
holds the 4096-key build under its budget, and refuses a forged
certificate as a soundness bug at the claim. CI's `lean` job builds
HaleCore and runs the test with the toolchain.

## Proofs about a linked artifact (GH #2544)

`hale verify --lean <dir> --lean-artifact <file>` adds proofs about the
bytes of one linked native executable or Wasm module to the package
described above. This section is experimental. Every proof in it is
about that one file. It follows the target, the target CPU, the C
compiler that built the runtime and the linker, and a build outside
the ones these proofs are checked for is refused.

### Build provenance

By default `hale build` writes no build record. With `--build-record`
it appends `.build.json` to the output path, including any extension.
The record gives the Hale and LLVM versions, C compiler and linker
names and versions, effective LTO mode, target triple, CPU and output
SHA-256. A relocatable object produced without a C compiler or linker
records both as `null`. Only recorded builds stage the output for
hashing and separate the native runtime cache by compiler release.

With `--lean-artifact FILE`, the package manifest's top-level `build`
has `source` set to `sidecar` when `FILE.build.json` is valid and its
`sha256` matches the artifact bytes. A missing, unreadable, malformed
or mismatched record selects `source` `artifact`. This includes a
concurrent publication where the output and sidecar came from
different builds. The fallback reads only the supplied artifact.

* For ELF, `compilers` and `linker_lines` report the compiler banners
  and the values following `Linker: ` in `.comment`. A missing linker
  line leaves the linker unknown, and a refusal says so. It recommends
  no linker: command proofs are checked under both links described below.
* For Wasm, `producers` preserves field, name and version from the
  custom section of that name.
* For Mach-O, `tools` records the tool IDs and versions from
  `LC_BUILD_VERSION`, with names for known tools.

Unavailable settings, including CPU and LTO in the fallback, are
`null`. A refused artifact proof prints the record. The digest binds
the record to bytes without authenticating tool descriptions.
Freshness checks ignore `build` and still compare the artifact digest.
No theorem, root, evidence label or coverage count depends on `build`.

#### Publishing a checked closed command

`hale build --verified-command N` selects the zero-based claim ordinal
of a structural word refinement. It implies a build record and opts
into derivation for this build. The closed `main` must end by printing
a direct call to a member on one constructor tree with literal word
fields. The command reader must select that ordinal. A member used only
in a check cannot justify printing another expression.

The compiler links in a private directory on the output filesystem.
It uses the same checked snapshot and the staged file for the Lean
package and checks the closed calls before reducing them to words.
`command_prints` must describe the reference applied to that input,
signed decimal output with one newline and zero status. The gate runs
the folded `ingest-lean` package audit against that file, checks the
generated dependency policies, requires bodies for the audited roots
and replays the exported terms using both `leanchecker` and `lean4lean`.
It checks the staged file digest again at publication. A proof refusal
leaves the previous output and build record untouched. The build record
remains provenance only.

This covers one invocation under the native or Wasm32 command contracts
below, including host formatting. It gives no linked all-input credit
and does not guarantee compilation succeeds for every source tree.

### Artifact bindings

`--lean-artifact` requires a package verb. The effective target determines
the artifact format. The compiler selects the integer profile below for
eligible free-function roots. The separate Wasm host-call profile can
cover a certified `forbid reaches(G, effects(syscall))` with
both edge kinds, no excluded functions, no phase filter and one free
`@export` root. An empty binding set or unsupported root fails emission.
The optional manifest `artifact` records the profile, byte count and each
ordinal, symbol and theorem. `Artifact.lean` contains the module or
the selected native windows. With either obligations or linked bytes, `--check-lean` compares
against a fresh emission before building. Supply the same flags at each
gate. A successful emission alone says nothing about the byte proof.

The `wasm32-env-notify-v1` profile assumes an externally validated Wasm v1
module of at most 32 KiB with a single `env.notify` function import at
type index 1. The decoder in `lean/Verification/Wasm.lean` specifies the
accepted instruction and section fragment. The checker resolves the
literal export and scans all instructions in each reachable body, even
after a branch. Unsupported reachable instructions, indirect calls and
missing bodies count as exposure. The bounded worklist in `Transfer.lean`
proposes a region. Its completeness is checked at the entry and every
edge, so exhaustion cannot silently drop an outgoing call. A host call
must be charged to an effect on its owner. The reflected path can have
zero steps when the owner is the source root, including calls between
target functions with the same owner. The source law excludes both that
case and paths through other owners. `c_N_bytes` establishes exactly this
structural fact for those bytes. The compiler makes no assertion about
build provenance, full Wasm execution semantics, an entire runtime, or
another target. Refusal of a candidate byte proof fails the gate and may
mean the supplied module lies outside the profile.

### Checking the linked Hale calling convention

`hale-int64-v3` binds claims on ordinary free functions to the named
entries that survived linking. No annotation is necessary. The compiler
selects the canonical functions in the resolved claim groups. It keeps
the original arena-ABI definition with `llvm.used`, even when LLVM
inlines it elsewhere. Wasm uses a hidden definition with `NO_STRIP`.
The retained names participate in the execution fingerprint. No second
implementation or public export is generated. The compiler also walks
incoming model calls transitively through eligible private integer
functions. It retains and proves a separate refinement of each such
enclosing entry after optimization. A checked receiver method can
contain an inlined function too. The result concerns the complete
optimized caller and does not require identifying the callee in its
machine code.

`artifact.coverage.call_sites` reports resolved model edges into the
selected entries. `enclosing_theorem` names the caller proof or is null
for an unchecked caller. `model_only_ordinals` lists emitted
model theorems with no corresponding artifact binding. Refusals remain
in `not_emitted`. These sets have different denominators. Inspect all
three when assessing coverage. `whole_program` is false. The manifest
describes obligations until `--check-lean` succeeds.

`artifact.entries` names the model function, symbol, arity, ABI and
invocation theorem. `artifact.bindings` ties each law ordinal to its
entry and byte theorem. A group with several functions has separate
bindings for the members. The artifact digest, length and effective
target identify the build. `--check-lean` recomputes these inputs.
Matching behavior does not establish which compiler produced the file.

| Boundary | Physical arguments and runtime premise |
|---|---|
| Native Hale call | A live caller arena occupies `x0` on AAPCS64 or `rdi` on System V x86-64. Up to seven or five integer arguments follow in registers. |
| Wasm Hale call | An `i32` arena is local 0, followed by up to 32 `i64` inputs. |
| Native `@export` | No linked proof. A claim over a native callback stays with its model theorem. |
| Wasm `@export` | The host calls the normal export after successful `_hale_start`. A command wrapper may run constructors before forwarding the integer arguments. |

`HaleWord.invoke` checks the frame shape, arena source and argument
count. `invoke_F` relates a legal invocation to the decoded result.
For a value law it proves the projected expression on every legal call.
Invalid contexts return no certified result. The runtime premises
include live storage, a valid stack and return address, loader behavior
and stable code mappings.

On x86-64 the value and receiver decoders interpret one instruction at
a time. `CMP` and `TEST` record the two compared values. `MOV` and
`LEA` keep that record, any other write drops it, and `CMOVcc` needs
it. Where a target CPU's scheduling places a move relative to a
comparison does not change the decoded expression.

A native `@export` callback has no linked proof. Its frame could only
be recognized as a fixed instruction sequence, and such a sequence
changes with the target CPU, the C compiler that builds the runtime and
the linker. A claim any of whose subjects is such a function is left
unbound on a native target. The manifest lists it under
`coverage.model_only_ordinals`, and the other claims and the command
proof are unaffected. Wasm32 decodes that kind of entry.

A native function that uses a scratch subregion is not matched against
a sequence either. Linux x86-64 and macOS ARM64 follow it one
instruction at a time into a tree of events, as "Entries in a scratch
subregion" describes. The other native targets leave a claim over such
a function unbound, in the same way.

An integer subject outside the target's argument limit also leaves
its entire claim unbound, including both sides of an equivalence.
A caller outside the limit remains a tracked site of a checked callee
with a null `enclosing_theorem`. A refused proof over a selected image
still fails replay.

The receiver proofs follow the runtime's caller-arena setter one
instruction at a time as well, on every target, and so does the session
proof for a keyed handler's wrapper on the two native targets. No linked
proof in this section compares a function with a fixed byte sequence.

A native proof also follows the link. A default build has LTO off. On
Linux x86-64 the build uses LLD when `ld.lld` is on `PATH`. Without it,
or with `HALE_NO_LLD=1`, the build uses the system linker. Command replay
handles both the local-exec TLS accesses produced by LLD and the
initial-exec accesses retained by GNU ld. A build with `LOTUS_LTO` set
inlines across the runtime boundary and is not among the builds these
proofs are tested on. `scripts/verification-cpu-matrix.sh` checks every
fixture across a list of target CPUs.

* The native object reader resolves a unique local text symbol for a
  private function. It checks the
  target, file extent and matching executable non-writable mapping. Each
  instruction window is bounded by the section, next symbol, any declared
  size and 128 bytes. The file limit is 128 MiB. Stripped or ambiguous
  entries fail. Symbol identity, object metadata and the declared native
  ABI are trusted.
* `Native.lean` models a register arithmetic fragment including
  multiplication and fused multiply-add. It leaves the hidden pointer
  out of the word environment. Reading the arena as user data, unknown
  registers, stack arguments and unsupported instructions block replay.
* `Setter.lean` follows the runtime's caller-arena setter and accepts
  it when its one effect is a pointer-width store of the first argument
  to the resolved thread slot. An instruction outside the fragments
  below refuses the build.
  On Linux x86-64 it decodes moves between 64-bit registers and a
  64-bit store to an `fs` displacement. `arenaSlot_runs` proves that
  executing them on any registers and slots changes that slot alone, to
  RDI, and reaches `RET` with RBX, RSP, RBP and R12 to R15 as they were.
  The ELF TLS symbol and segment give the displacement.
  On macOS ARM64 it evaluates the frame push and pop, register moves,
  the page-relative descriptor address, the load of the resolver, the
  call through it and the store, on the values the registers held at
  entry. Stack updates preserve 16-byte alignment. Both words of a
  pair save or restore must fit below the entry stack pointer.
  The return needs the entry stack pointer, X18 to X29 and X30.
  The only call allowed goes through the first word of the runtime's
  own TLV descriptor with that descriptor in X0. The platform's
  resolver is a premise: it returns the thread's variable in X0 and
  keeps every register but X0, X16, X17 and X30, and the stack at and
  above SP. ARM64 has no theorem over every state yet.
  On Wasm32 it follows constants, the parameter and `i32.store` on an
  operand stack and checks that the address is aligned and in bounds.
  `arenaSlot_runs` proves that on every initial byte heap and every
  i32 argument the decoded operations finish with an empty stack,
  install the argument in that four-byte slot and preserve all bytes
  outside it. The effective address adds the offset without wrapping.
  The checker uses the module's minimum memory size. Identification of
  that slot as the runtime's caller arena still depends on the linker
  name and runtime layout.
* Wasm packages include the entire validated v1 module up to 32 KiB.
  Three cases admit modules up to 64 KiB. A sampled command with
  several workers includes the bus runtime. A keyed session claim
  can include the bus runtime, even when the reply layout leaves
  that claim at the model level. A closed command observed through
  a returned constructor value can include all the linked helper
  functions. All use the complete module in the proof and digest.
  The separate host-call profile keeps its original limit.
  Function imports used elsewhere, such as `printf` in `main`, count
  towards the function indices. The checked entry and its initializer
  cannot call an import. Other import kinds are outside this profile.
  `WasmModule.lean` resolves private entries through a unique linker
  function-name map, rejects a public export of that name, and checks
  the full arena-first signature and body. Private symbol identity
  depends on retained, trustworthy names. Public entry resolution uses
  the export section. It checks the presence and type of `_hale_start`
  and assumes successful initialization. The accepted public body has
  optimized away the unused arena access. A direct word call resolves
  the defined function index and signature, pops the actual arguments
  in Wasm order, and starts a fresh frame. The callee receives up to
  32 words, optionally preceded by the original parent arena. Its one
  word result goes back on the saved caller stack. Local moves preserve
  the distinction between words, comparisons and arena handles.
  An `i64.shr_u` with a constant count uses the low six bits of
  that word and shifts in zeros. It consumes two words and leaves
  one. Signed right shifts and variable right shifts remain outside
  this fragment. Each frame admits up to 64 extra locals in at most 64
  groups. The whole
  straight-line path has a 4096-instruction decoding limit including
  nested calls and returns. For an `i64.mul` with a negative literal
  on top of the stack, `product_eval` proves that subtracting the
  product of the negated coefficient from zero gives the same wrapping
  result. This keeps coefficients small during arithmetic replay and
  still charges one instruction. Progress assumes sufficient engine call
  stack for those activations. The public wrapper's optional leading void
  initializer is checked separately over a finite tree of calls, blocks,
  arithmetic and constant-offset memory accesses within the declared
  minimum memory. Unrecognized reachable code fails closed.
* For the value of a private Wasm word function without a scratch
  region, `WasmBranch.lean` also interprets empty blocks, `br`,
  `br_if` and early `return`. Branch depths count active blocks in the current function.
  Each arm runs to completion with its own locals, operands and caller
  frames. The shared word comparison selects the returned value.
  Each path allows up to 512 instructions and six conditional branches.
  Both arms must check. A value derived this way supplies no fixed
  instruction trace for constant-time, step or deadline proofs.
* A private Wasm value can also use the typed word comparison in
  `WasmAgreement.lean`. Unsigned i64 order flips the high bit before a
  signed comparison. A variable left shift uses the low six count
  bits to select wrapping powers of two. An i32 shift uses five bits.
  Wrapping to i32 discards the upper half. Extending an unsigned i32
  fills it with zeros. The reader keeps arena handles separate from
  these data words. Where the shared finite comparison cannot decide
  a whole expression, it may compare a choice, sum or mask by its
  parts. A negative verdict from the finite comparison is final.
* `WasmTable.lean` follows direct helpers and reads little-endian words
  from active data segments. The additional search has fuel 1024 and
  spends one of twelve splits at a conditional branch or helper call.
  Each load considers up to eight consecutive words starting at a
  literal base. The proof compares the actual wrapped address and
  adds the memory offset without wrapping. Every reachable load must
  select a word wholly inside one unambiguous segment and the module's
  initial memory. The shared finite checker verifies that coverage for
  all inputs, even when the loaded value would be discarded. The caller
  must preserve the initial bytes up to entry. When reached, the named
  arena operations must succeed, create fresh children, preserve the
  table bytes and implement their runtime contracts. The reader checks
  the callee identities, signatures, parent and LIFO releases. This
  conditional value path supplies no observation of cost or progress.
  Ingestion reads the decoder dependency of each linked definition.
  It checks these premises both on the entry and on every claim that
  uses its value, including a comparison with a second entry.
* `Word.lean` defines a common expression semantics. Lean reduces the
  decoder on closed bytes, proves the resulting expression agrees with
  the original projected expression for all tuples of 64-bit words
  (including products of different arguments), then uses the
  `ensures` theorem to obtain `c_N_bytes`. A separate `forbid reaches(G,
  effects(syscall))` binding checks host freedom directly. A function
  returning the wrong value can still satisfy that isolation property.
  `terminates` and `deadlock_free` use totality of the decoded word
  expression. This includes private Wasm entries where both arms of a
  structured branch have a checked result.
* A linked `noninterference` law produces a theorem comparing the results
  of the linked function when only the named argument varies. An `equivalent`
  law requires two eligible functions in the same linked file. Both symbols
  are resolved and refined independently before their results are
  compared at every common input. The manifest records both bindings.
* For `constant_time` the two observations are instruction positions
  and data addresses. The arithmetic instructions have no data-memory
  operand. TLS resolution, the return address and stack location are
  shared public context.
  The Wasm implementation uses locals and the operand stack. Before it
  receives the arguments the initializer can read public state at checked
  addresses. The two runs share that public initial state and schedule,
  so their initializer trace is shared. Decoding records the entire
  remaining instruction path through the return. The theorem quantifies
  over both input vectors and any shared startup trace, allowing different
  results. The model excludes operand-dependent instruction latency,
  hardware speculation, physical emissions and differences in public state.
* Linked `step_bound` and `deadline` check decoded instructions.
  The bound includes returns, an upper bound on Wasm initialization
  (including nested calls and both sides of a skip) and the wrapper.
  Code executed by the external TLV resolver is outside the instruction
  count. A time allowance must cover the full resolution cost at its
  call site.
  `step_bound` produces `c_N_bytes` and a corollary `c_N_cost` that
  bounds cost by `delay + step * n` for arbitrary natural parameters.
  For `deadline` the caller supplies an upper bound per instruction and
  total scheduling delay. The kernel checks the inequality. It
  cannot validate the assumptions on a particular system.
  These are proofs under the documented decoder semantics. Neither the
  object reader nor the equivalence of these decoders to the complete
  hardware and Wasm specifications has been mechanized.

### Wasm32 quantity entries

For checked additive and half-even quantity groups, the Wasm reader
resolves each member by its source function and follows
forwarding calls with separate stacks and locals. The source judgment
supplies the denomination, operations and any conversion policy. An
`i64` signature alone supplies none of these. The manifest names the
unit definitions, conversion ratio and reference where applicable.
See `tests/lean/regressions/wasm-quantity.hl` and
`tests/lean/regressions/wasm-denominations.hl`.

`WasmCount.lean` checks a signed 64-bit result for every input.
Addition and subtraction wrap. The source arithmetic laws give exact
physical readings under their stated range conditions. For a checked
positive denominator, both signed division traps are excluded. The
reader evaluates division before selection, follows the sign mask,
unsigned comparison and parity computation, and checks the result
against the reference. A result satisfies the source unit and
ties-to-even relation exactly when execution returns that result.

A private definition uses the ordinary Hale convention. The live
parent occupies local zero and the user arguments follow it. A
retained symbol proves entry behavior, leaving optimized callers
and inlined sites separate. In `tests/lean/verification/revolutions.hl`
the compiler can remove cancelling operations entirely. The returned
local must still agree with the checked expression for every input.

Every public quantity entry requires a defined `_hale_start` export
of type `() → ()`, even if the parent load was optimized away.
For an export using a scratch arena, the reader runs the exported
`_hale_start` from an initialized host environment. Its stores must
place the parent at the actual load address and constructor writes
must preserve that slot. Creating a child consumes that parent.
A caller-arena setter, if present, must use the parent. Destruction
must consume the child. These results assume a validated module,
defined accesses, successful initialization and noninterfering
runtime operations preserving those slots. They do not cover host
code or an arbitrary sequence of calls between startup and entry.

### Strings and expanded reachability

`hale-string-v1` applies to unrestricted `forbid reaches` claims with
an expanded graph. Every root must be an ordinary private function
from `String` to `String`. The body must return a chain of one to 16
`std::str::trim`, `lower` or `upper` calls on the sole input. The
compiler matches each primitive occurrence to its own edge in the
expanded model. An extra call or delivery fails selection. A package
with other entry profiles uses `hale-mixed-v1`.

For each selected root, `c_N_fF_bytes` requires the linked operations
in expression evaluation order. `HaleText.transfer` proves that each
operation has a step from the root. Both the root and each operation
must lie outside the forbidden group or carry none of the forbidden
effects. The operation list gives the same result on every input under
the runtime contracts. The source projection supplies the association
of operations to graph vertices.
The checker follows up to 256 instructions at the private entry, with
a native window of up to 1024 bytes. The live caller arena precedes the
input pointer in `x0,x1`, `rdi,rsi` or Wasm `i32` locals 0 and 1.

The decoder tracks identities through calls, stack saves, registers
and locals. The entry must create the child from its parent, set the
caller arena, select the child for each primitive, pass each result to
the next call, clone the final value into the parent and destroy the
child before returning the copy. The contracts assume a live input
with no embedded NUL, successful allocation, valid borrowed values,
faithful cloning and successful cleanup. Case conversion changes only
ASCII letters. Trimming removes space, tab, carriage return and line
feed at either end. Runtime helpers are identified by the linked calls.
Their implementations and internal effects remain trusted here.

### Closed command observations

When a checked function has a caller in `main`, the compiler also tries
to project every statement in the command. The integer form begins
with an empty entry locus and ends with a single `println` of an Int.
Between them it accepts immutable integer locals, private receivers with
known initial fields, modeled method invocations and the supported
integer expressions. Each assignment gets a fresh slot. All right hand
sides of one method use its pre-call snapshot. An unsupported statement
leaves the command out of the manifest. This does not prevent checking
independent entry claims.

`artifact.command` records the theorem, receiver layouts, call count
and assumptions. `command_checked` equates two observations for one
invocation on a fresh process or instance with no external inputs.

For a signed Wasm command, `artifact.command.prints` separately inventories
`command_prints`. It derives `HaleIR.PrintsWord` for that closed invocation
from the linked result and the word selected by the source projection.
The target observation requires a signed word in range and status zero.
A missing result or a text result has no successful status. The host
must render that signed argument in decimal with a trailing newline and
no other output. Relating the word to a separate specification for a
particular input still needs a proof of that relation.

* The source computation produces the word passed to signed decimal
  printing, the private field values in projection order at that point, the
  number of completed method calls and the normal exit code.
* The linked computation must produce exactly one matching print
  argument and format string, recover each field at its physical byte
  offset, count the corresponding calls to the caller arena setter and
  return the same exit code. The count alone says nothing about the
  sequence of intermediate values. The separate update and history
  theorems cover individual transitions.

The string form consists of the empty entry construction and a single
`println(f(literal))`. The input has up to 512 bytes and no embedded
NUL. The linked command must read that literal with its terminator from
immutable native data or from the unique covering Wasm data segment.
It must execute the same primitive chain inline, release the child
and pass the surviving copy to `puts`. The compared observation includes
the input bytes, the primitive sequence, the output bytes before the
host adds a newline, and the exit code. Matching only the final print
cannot establish this theorem.

#### A structural command and the functions it calls

A command that a structural projection covers is checked on Linux
x86-64 and macOS ARM64 under the profile `hale-command-v1`. Its `main`
works with constructor values, calls source functions that stay
separate in the linked file, and may make assertions before its one
signed `println`. The checker follows the linked instructions of `main`
and of every local function reached from it by direct calls. That includes
functions `main` alone uses, such as one that reduces a list to the
printed word, which no claim has to name. There can
be up to 64 such functions, each within 16 KiB. No function or
constructor is recognized by name. A shape that the readers do not
model leaves the command out.

`artifact.command` has these fields in addition to the ones above:

* `routines` lists each linked function that was read, with its symbol,
  address, offset and size. `function` is present when the routine is
  the body of a source function.
* `assertions` is the number of source assertions that must have
  passed when the line is printed. A linked command that skips one is
  refused. An assertion that fails in the source leaves no line to
  certify.
* `calls` names `command_calls`. It proves that a stated list of
  requests, with their arguments and results, is the list of calls the
  source command makes. During the linked run, each completed call of a
  source function must have arguments and a result in memory that
  represent one request in that list. A file that computes the same
  final word from other data, or with two errors that cancel, is
  refused. The check is per call. It does not state that the linked
  calls occur in the same order or number, since the optimizer may
  inline or merge them. When every source call of a function passes
  the same word in one place, the optimizer may build that word into
  the function. A linked call may then leave it out, or keep an old word
  in its place. The other arguments must match in order, and the result
  must be the source function's at that word. The function is then run
  without the words that matched no argument, so one that still reads
  such a word is refused. A linked call that can stand for several
  source calls is accepted if it is one of them under these rules.
* `reference_outcome` names the source theorem for the claim's
  reference. `command_reference` equates the printed word with it, and
  `command_prints` states `HaleIR.PrintsWord` for the reference word.
  For a claim that an expression compiler agrees with an interpreter,
  the linked command prints the interpreter's result and exits with
  status zero.
* `requires` and `host` state the assumptions: a quiescent runtime, a
  valid stack, successful runtime contracts and host calls, and arena
  blocks that are fresh and disjoint. A block's address has no known
  value, so a run that depends on one is not certified.

For Wasm32, `hale-command-v1` also covers a closed command that
prints the result of a certified member on one constructor input.
Each assertion compares two calls of a member or the reference on the
same input. A family can have recursive fields and 64-bit words. The
reader follows the export wrapper, `main(0,0)`, and reached direct
calls, including typed returns and dispatch through `br_table`. The
Wasm file itself supplies the instruction stream.

Arena handles stay opaque across locals and nested calls, including
subregion creation. A routine can pass a handle to another routine or
an arena service. Using it as a number, condition, address or return
value fails the check. An ordinary integer cannot stand in for a handle.

* `input_frame` names `command_input`. It relates the decoder in each
  direct call's pre-call memory to the family's constructor tags,
  pointers and word slots in live blocks.
* `command_checked` compares the direct application calls in order,
  including their arguments and results, the assertion pass events,
  the signed print and the zero export result. Expanding those
  applications through their source equations must give the request
  list of `command_calls`. Nested target calls execute from the
  module. The comparison of call identities is at the boundary of
  `main`. The command uses `reference_outcome` and the certified
  member's print transfer to obtain `command_prints`.
* This profile requires a validated single-memory module on a fresh
  instance, the reserved runtime contracts, clear assertion state,
  separate stack and runtime storage, and sufficient memory.
  Successful allocations must follow the aligned fresh addresses
  modeled by `HaleWasm.Trace.reserve`. The host renders the checked
  `%lld` conversion and newline with no other output. The exit
  observation is the return from the export. A JavaScript launcher
  may ignore that value.
* A failed assertion, an unsupported reached instruction, or
  exhaustion of a reader bound cannot certify a successful command.
  The limits are 2,048 command steps, 512 instructions on a function
  path, 128 nested activations and 64 constructor levels for decoding.

A second Wasm32 case covers a command without assertions that prints
a word computed from a returned constructor value. In this case
`artifact.command.returned_values` is true. The module must make a
direct call of a source function returning data when any such function
is retained. If all producers were inlined, `consumer_if_inlined`
identifies the outer word function whose sole input is the result of
a claim member. It must have exactly one request in the source trace
and be called directly by the linked command. The incoming heap must
then contain that entire result. The reader interprets all reached
calls, including compiler-generated copies.
For each completed call with a retained name from the command's source
equations, the argument values in the incoming heap and the result
in the outgoing heap must match one request in `command_calls`.
Inlined and merged calls can change the number and order of calls.
This case checks membership for each call, with the same allowance
for a constant word argument as on native targets.

Wasm signatures distinguish i32 pointers from i64 words. A data value
has a four-byte pointer to a tagged constructor. Starting four bytes
past the tag address, each eight-byte slot holds a word or a four-byte
child pointer. Only the active fields of the selected constructor
are read, and every access must be in a live block. Constructors can
refer to their own family or any earlier family in the source equations.
Unsigned byte loads extend a single initialized byte to the result
width. Unsigned word comparisons use the same signed order after
flipping both high bits. Integer remainders use the actual signed or
unsigned Wasm operation. Both refuse a zero divisor. The signed
minimum word modulo minus one gives zero. Both left and logical right
shifts use the low six bits of the count. The trace names a remainder
or variable shift by a negative index, disjoint from the unsigned
indices of linked functions. The calculation preserves the heap and
uses no runtime assumption.

`command_input` proves that a successful read satisfies the same
`HaleWasm.Heap.Stored` relation as the single-family decoder.
`command_reference` uses the source outcome to transport the printed
word through the data-returning member. The same runtime and host
conditions apply, including faithful retained names. The importer
checks the command record, the source call list, the inspector and
the print transfer against the imported declarations.

The command theorem covers only the one command in `main`. An ordinal
stays in `coverage.model_only_ordinals` unless a separate binding proves
the universal claim for every member.

For Wasm32 a `recursive-image` binding proves a finite constructor map
for arbitrary input. `StructuralTrace.lean` reads the named worker and
copy helper from `artifactBytes`, checks both complete signatures and
uses the same `Trace.structuralBody` trees as the command reader.
`HaleWasm.Heap.Spine.Runs` is the interpretation at the level of
separate constructor frames. The entry takes a live parent arena and
the input wrapper. The copy takes the wrapper first. In either case
the observation is the complete returned image.

* The input is an immutable, well-formed image. The frame interpreter
  distinguishes its wrapper, payload, child and words. It checks the
  widths and displacements of loads, including zero-extended byte reads.
  A pointer cannot supply a scalar term or branch test.
* Allocation sites name fresh blocks in the parent. Writes must stay
  within the requested sizes and fill distinct, correctly sized slots
  of a wrapper and a tagged payload. The output layout determines the
  active fields. A child result must come from the same routine called
  on the input child. A worker must pass its entire constructed value
  to the resolved copier and return that result.
* The source equations provide one arm per constructor. In the
  table case a word is followed by an optional child.
  A finite word table is applicable only after proving that all
  linked branches and stored words use the same masked field. The
  proof checks all values through the mask, up to 1,024 entries.
  The copier has its own induction over unrestricted field values.
  The input induction composes these steps and the source refinement
  transfers the result to the declared reference. No depth bound on
  the input comes from the command decoder.
* The proof assumes a validated module, faithful retained names,
  successful noninterfering arena operations, sufficient stack and
  memory, and disjoint fresh aligned allocations fitting Wasm32.
  This is a conditional entry theorem in the frame interpretation.
  Concrete allocation success, an equivalence with the concrete heap
  interpreter and reachability from an exported command remain separate.
* Ingestion checks the imported group, member and reference identities,
  the three theorem types and their source and copy dependencies.
  It reconstructs both layouts and every image equation from the
  imported inductive types using arbitrary field variables. An
  evidence label binds each entry, its assumptions and the binding row.
  An absent member prevents group credit.

On Linux x86-64 and macOS ARM64 a `recursive-image` binding proves
the same map from the linked native file. `NativeSpine.lean` reads the
worker and its copier from their windows, the bytes at the two private
symbols, on the event trees of the native readers (`followSysV`,
`followARM`), and writes the same plans as the Wasm32 interpreter.
`HaleNative.Spine.Runs` is the interpretation, with the same cases.
On both targets a wrapper is an eight-byte pointer, and a node has a
four-byte tag at offset 0 and field j in the eight bytes at 4 + 8j. The
worker takes the parent arena and the input wrapper in the first two
argument registers (RDI and RSI, or X0 and X1) and returns its
copier's result. The copier takes the value, then the arena. The
allocators (`lotus_arena_alloc`, `lotus_arena_alloc_reusable`),
`lotus_arena_create_subregion`, `lotus_set_caller_arena` and
`lotus_arena_destroy` are recognized by address.

* A word loaded in fewer than eight bytes is the word under that
  width's mask. Masked again with fewer bits it is the word under the
  second mask, so the finite table above applies.
* The rows covered are the table case: one node over the child's
  result. A row that builds several nodes, a closed suffix or a routed
  word expression keeps the member model-only on these targets, and so
  does one that takes a remainder, which a map's plan does not name.
* The entry row adds `worker` and `copier` (symbol, address, file
  offset and window length) and `runtime` (each routine's symbol and
  address). The assumptions are a linked native file, faithful private
  symbols, a live parent arena, a well-formed immutable input, sufficient
  stack, and successful fresh aligned disjoint allocations with
  noninterfering arena operations. What the runtime routines do is not
  proved here.
* Ingestion checks the same identities, theorem types and image
  equations as for Wasm32, over `HaleNative.Spine.Image`. Given the
  linked file, it finds each window and routine again, and requires the
  imported entry's addresses and bytes to equal them. Without the file
  the theorems are about the windows the package states.

On the same targets an `initialized-recursive-image` binding proves a
worker that carries words: a control word, and forwarded words, entered
by the member with its initial words. The worker takes them in the
argument registers after the wrapper (X2 to X7, or RDX, RCX, R8 and
R9). `NativeSpine.lean` reads each phase of the linked worker as on
Wasm32. The self call records the words it passes. A node built over the
child's result resumes with them, and a worker that hands the child's
result straight to its copier resumes with no row of its own.
`HaleNative.Spine.Processes` is the interpretation, as
`HaleWasm.Heap.Spine.Processes` is for Wasm32. The proof text is the
Wasm32 text with the entry in place of the module. The word lemmas
come from the target-neutral part of `StructuralState.lean`. The
worker's and the copier's windows are opaque definitions, which the
kernel reads byte by byte. Each transition is checked with the entry
abstract, and the induction states each frame equation through
`advance_stage`, proved once for every entry, so that no checker
normalizes a phase's whole plan to connect the two.

* The binding records `structural_worker`, `initial_words`, and, as on
  Wasm32, `forwarded_words` and `initial_offset` where they apply. The
  entry's `forwarded` is the control word's position, and its arity
  counts the arena-free arguments.
* Ingestion checks `Processes` at the initial words for the member and
  for the reference, the copy, and that the member is the worker entered
  with exactly those words (`f_member x = f_worker x w₀ …`, by `rfl`).
  A law over the input and forwarded words names its functions through
  their uncurried entries, as on Wasm32.
* If the original law has a sequence bound on a forwarded word, the
  binding's `capacity` names that theorem, as on Wasm32, and the linked
  conclusion includes the same output's nonterminal count bounded by that
  argument read as an unsigned word (`stored.hl`'s `stream`,
  `framed_sums.hl`'s `frames`, and `literal_run.hl`'s `scan` on ARM64).
  Ingestion requires the row to name the claim's own bound at the same
  argument, and the root's proof to use it, and restates the root with the
  bound. There is no credit for writes into caller-owned storage here.
* A step may take a signed remainder by a constant, which the compiler
  writes on ARM64 as the high word of a signed product (SMULH), shifts
  and a multiply back. The reader names the high word as a reserved call
  and writes it into the plan as `Plan.mulh`, which `act` evaluates with
  `HaleNative.Arith.smulh`. A test may compare one, two or four bytes in
  the signed order, the operands sign-extended (`Test.signedOrder`), or
  a single bit (TBZ, TBNZ). The native transition proofs rewrite with
  facts `NativeArith.lean` proves for every input: the remainder by
  65521 through the high multiply (`adler`), the header test of a
  remainder by 31 through a multiplicative inverse (`header31`), a
  32-bit mask under a shift (`shr8Low`), and, on ARM64, the byte a shift
  keeps from a complement taken at 32 bits (`notShr8Low`). They also close a goal whose
  sides differ only in how a sum's terms are grouped (`ac_rfl`), as the
  compiler may group a sum of words otherwise than the source. The
  Wasm32 proofs do neither.
* The native reading covers a worker whose words all reach the linked
  worker, and whose steps it can write. It takes as many words as there
  are argument registers after the arena and the wrapper: four on
  x86-64 and six on ARM64. A word passed on the stack is not read, so
  `stored.hl`'s six-word `stream` links on ARM64 and its claim stays
  model-only on x86-64. A remainder, in a step or in a helper it calls,
  must be by 65521 or 31. No word may be one that every recursive call
  passes on unchanged, either as the member's literal or with nothing
  else reading it: the compiler folds or erases such a word, as on
  Wasm32 (`carries_register`). And its steps may hold no shifted mask,
  whose proof text is written for the Wasm32 reader's form of a shift.
  Any other worker keeps its claim model-only, and no proof of it is
  written.
* On ARM64 and Linux x86-64 a step may insert low bits below a shifted
  word, `(x & k) ^ (y << n)` with `k` below `2^n`, as `literal_run.hl`'s
  `scan` and `pair_bits.hl`'s `pack` do. The transition proofs rewrite it
  as a shift (`joinLowShl`), where Wasm32's `joinLow` writes a product by
  a power of two, and drop the mask an ARM64 bit-field insert keeps under
  the shift when it covers every bit the shift keeps (`shlMasked`). On
  x86-64 the compiler writes the insertion as a 32-bit `andl` and a 64-bit
  `leaq` doubling sum; `NativeArithX86.lean` folds the outer 32-bit mask
  (`maskLow32`, `mask32BeforeLow`), collapses `leaq` doubling trees to
  shifts (`doubleShl1`, `doubleShl2`, `doubleShl3`), and equates the
  disjoint bitwise combination with the 64-bit sum (`orDisjointShlLeft`,
  `orDisjointShlRight`, `xorDisjointShlRight`).
* An emitted worker whose transitions still do not match the linked
  code makes the package fail to build, and ingestion refuses it. A
  changed linked file is refused the same way.

On Linux x86-64 and macOS ARM64 a `composed-recursive-image` binding
proves a member that reads, with a worker that carries words, a header
the member puts on a framed writer's result: `stored.hl`'s `corrupt`,
which reads `blocks(xs, 1, 0, 1)` under the zlib header with `scan`.
The writer is a recursive worker with words whose cases push words and
copy, the empty case ending in a terminal helper. `NativeBuilder.lean`
reads its seed and fold plans from the linked writer, following the call
into the terminal and through the writer's copier, as
`StructuralBuilder.lean` does for Wasm32. `HaleNative.Spine.Folds` is the
interpretation. The proof text is Wasm32's, with the entry in place of the
module. The root states two conjuncts: the writer from its initial words
(`Folds Prior.entry Prior.terminal w₀ (Input.image x) (Output.image (writer x w₀))`),
and the reader from its own over the header on the writer's result
(`Processes entry r₀ (Input.image (Prior.assembled x)) (Output.image (f_ref x))`).
The header and the two calls are the member's own code. The caller row's
`frame_n_i_worker` reads them (below); the root does not. So a composition
binds only for a member whose caller row the same package writes with that
worker theorem, naming the same reader, writer and words; otherwise its
claim stays model-only. Ingestion requires the row as well. A member whose
linked code calls a helper out of line to build the header or call the
writer (`stored.hl`'s `direct`, through `encode`) has no such row: no
theorem reads that helper's own code, so its claim stays model-only.

* The binding records `structural_worker` (the reader), `initial_words`,
  and `prior`: the writer's `copier` and, where the file has it, the
  function the writer's result comes from (`structural_worker`, `symbol`),
  with `frame` naming the writer, its terminal, their symbols, the
  writer's initial words, the reader's symbol, and `entry`, the writer's
  entry (`NativeMap<n>_<f>.frame`). The entry row adds `prior`: the
  windows of the writer, the terminal and the writer's copier, the
  writer's word count, and on x86-64 any read-only `.rodata` jump-table
  slices (`tables`) formed in those windows (just as `entry` records the
  reader's `tables`).
* The native reading covers a member over its input alone, whose reader
  forwards no word of its own and is covered as above, and whose writer
  takes at most six words and only pushes words and copies, any remainder
  by 65521 or 31. On ARM64 a writer passes its sixth word in X7 when it
  calls itself, so the writer's reading lists X7 after X0 to X6; on System
  V x86-64 `NativeSpineX86.followWriterSysV` reads the fifth and sixth
  writer words from `[RSP+8]` and `[RSP+16]` above the entry return
  address and lists all eight C-ABI call arguments (`RDI`, `RSI`, `RDX`,
  `RCX`, `R8`, `R9`, `[RSP+0]`, `[RSP+8]`). On both targets each call must
  pass exactly the writer's words. No word may be one that
  every recursive call passes on unchanged and every call of the writer
  that the package sees passes the same literal: the compiler may fold
  it, so that the linked writer takes one word fewer. The member, the writer, the terminal, both copiers and
  the reader must all be in the linked file. A member the compiler inlined
  (`settled_journal.hl`'s `posted`, a call of `unseal` on `archive`)
  leaves its claim model-only.
* Each of the writer's plans is decided on its own (`checkedStages`), and
  its remainders by 65521 rewrite as the reader's do, with the sign flip's
  operands in either order (`adlerXor`).
* Ingestion finds the three windows (and on x86-64 any jump-table slices
  on either entry) again in the linked file. It checks
  both entries' images, that the writer's output image is the reader's
  input image, that `frame` is the writer's entry, `Folds` at the writer's
  initial words, `Processes` at the reader's, that the member is the
  reader over `Prior.assembled` (by `rfl`), and the root.

On the same targets, a member of a `refines` group that is a
straight-line caller has an `artifact.callers` row. Such a caller opens
a subregion, calls source functions, builds constructors in place and
copies its result into the caller's arena. `NativeFrame.lean` evaluates
the caller's event tree, as the native routine readers build it
(`HaleProgram.readArm`, `readSys`), into a source term over its own
parameters. The term holds for every value of the arguments.

* The convention is the hale arena ABI. The caller's arena comes first
  (X0, or RDI), then the source parameters in the target's order, the
  stack's words after the registers. The result returns in the return
  register.
* A call of a linked source function is that function applied to the
  first words it takes after the arena. A deep copy into the caller's
  arena (`__hale_deep_copy.<type>.shared`) is the image it copies only
  for a value of that copier's own family: a linked function's result of
  the family, a parameter of it, or a constructor whose fields are, word
  by word and family by family, the family's declared fields. The row's
  `linked.copy_families` gives each copier's families (two families'
  copiers folded at one address must declare the same fields),
  `linked.results` each linked function's result family and
  `linked.fields` each family's fields, which the audit holds to the
  constructors of `HaleIR.Equations{n}.D{k}` as declared. A copy of
  another family's value leaves the tree unevaluated, so a member that
  calls the wrong family's copier is refused. With the file, each
  `copy_families` symbol must be at its address. `copier_facts` names, for
  each copier, the package's own theorem that it `Runs` the copy of every
  image of its family, or none. A theorem named there must be the
  `refinement` of an entry of one of the claim's own bindings (or its
  prior's `_prior_copy`, on a composed binding) whose copier is that
  family's symbol at that address; the audit restates it as `Runs` of
  that entry's copy over exactly `HaleIR.Equations{n}.D{k}`, with the
  entry's copier at that address by `rfl`. A name that only appears
  somewhere else is not enough. A copier with none is open: the row still
  reads its copies as that family's, as its symbol says, but it credits
  nothing by itself. An eight-byte cell holding a block with a four-byte
  tag and every field written is a constructor. The subregion services
  must open and close in order. A load, a branch, a word computed by
  arithmetic and any other call leave the tree unevaluated.
* A `composed-recursive-image` binding links only where every copier its
  member's caller row lists has such a reading. A row lists every deep
  copier among the claim's linked routines, not only those the member's
  own code calls. That scope is conservative: a composition can be left
  model-only over a copier its member never calls, but none rests on an
  open one. `hale verify --lean-artifact` applies the same rule before
  it writes the binding, so a composition with an unread copier is never
  written and its claim stays in `model_only_ordinals`, rather than being
  written and then refused by `hale ingest-lean`.
* Each member row's linked table declares the member's own parameters
  from its source sorts: a `BitVec 64` parameter is a word (`words`), a
  `D{k}` parameter is of family `k` (`params`), and no other sort is
  accepted. A register past the member's arity, or of a parameter in
  neither list, is no value, and a data parameter is never a word. The
  audit restates both lists from the row's `inputs`.
* The theorem `frame_n_i` states `HaleNative.Frame.agrees`. The term the
  tree evaluates to and the member's body agree once every source
  function of the claim's equations that is one term (parameters, words,
  constructors and calls) is unfolded, on both sides. So the comparison
  does not depend on what the compiler inlined. `frame_n_source_i` and
  `frame_n_def_f` state, by `rfl`, that the member and each unfolded
  function are those bodies in `HaleIR.Equations{n}`.
* A row is `reduced`: its `open` list names the recursive functions the
  member still applies, and what they compute is their own theorem. A
  row never links its claim. It is emitted only when every function it
  leaves open is on a cycle of calls, since the compiler may inline any
  other function, and when no parameter of the member or of a function it
  leaves open receives the same literal at every known source call, since
  the compiler may specialize for it. A recursive function's own call that
  passes a parameter on unchanged is not counted, so a worker every other
  call passes one literal is taken as specialized for it. A function
  specialized for a call from a `main` that is not a source command fails
  its theorem, and the build reports which caller.
* The assumptions are the hale arena ABI and arena services that succeed
  as contracted.
* A member whose body is one call of a worker that an
  `initialized-recursive-image` binding of the same claim proves, with the
  binding's words, also has `worker` on its row. That is the theorem
  `frame_n_i_worker`, decided: the linked member evaluates to exactly that
  call, its target is the binding's `entry.worker`, and no other linked
  address is that function. The words are the binding's own list: the
  member's forwarded parameters, with `initial_words` spliced in at
  `initial_offset`. The binding's `_map` theorem then covers the call the
  linked member makes. Ingestion finds the binding again, rebuilds the
  words, requires the row's body to be that call, and restates the theorem.
  The row stays `reduced`.
* A member whose body, once its one-term definitions unfold, is a reader
  worker applied to constructors over exactly one call of a frame worker,
  each with a `composed-recursive-image` binding's words, also has
  `worker` on its row, with `frame` naming the frame worker and the
  binding's `prior.frame.entry`. Its `frame_n_i_worker` is decided: the
  linked member's evaluated term is exactly that term, with no definition
  unfolded on the linked side, so the member's own code builds the
  constructors and calls the frame worker; the reader's target is the binding's `entry.worker` and the frame
  worker's is `prior.frame.entry`'s `worker`; and no other linked address
  is either function. The reader's words are rebuilt as above; the frame
  worker's are `prior.frame.initial_words` after the member's input. The
  constructors are the source's, not the binding's. Ingestion unfolds the
  row's checked body through its checked definitions, requires that term
  and both word lists, and restates the theorem from it. The row stays
  `reduced`.
* A native `composed-recursive-image` binding links its claim only through
  this row. Its binding proves both workers but not the header and the
  two calls, which are the member's own code, so a member whose caller
  row would have no composed worker theorem (one the reading does not
  follow, whose body is not a term it writes, whose calls are not the
  binding's, or whose own code calls a one-term definition out of line,
  as `stored.hl`'s `direct` calls `encode`, since no theorem here
  reads that definition's code) leaves its claim model-only, and the build refuses a
  composed binding without such a row. Ingestion refuses a native
  composed binding with no row for its member that carries a composed
  `worker`; with `--artifact` that row's window is found again in the file.
* Open, and not claimed: what the callees and the deep copies compute,
  that the routine at a callee's address is the source function the row
  maps it to, and the correspondence between the evaluated term and the
  caller's memory. The term is about the event tree. No theorem here says
  the returned word is stored as that term's image, and no row covers the
  heap or the whole claim.
* Ingestion renders each row's body and definitions again, as
  `Frame.Val` terms and as terms of the claim's equations, and requires
  the package's body, its definitions and their `rfl` theorems to be
  those. Each source theorem applies its function to every parameter,
  ascribed the function's result type, so a shorter parameter list does
  not elaborate. The row's function must be a member of the claim's
  group: one of the `returns_i` the imported claim theorem `c_n` rests on.
  Its `open` callees are derived from the checked body and definitions,
  and its name, symbol and linked routine names must be the projection's.
  Every linked routine's function takes exactly its stated arity (checked
  in the claim's equations), and no two linked names share an address.
  It also requires the linked names, the quiet targets and the routine to
  be the ones the row states. Given the linked file, it finds
  each caller's window, the read-only data the reader was given and every
  linked name's address again, and requires the package to equal them.

If a projected word sequence has an unconditional
`structural_projections[].word_fit` proof, a recursive image binding
can carry `returned_bytes`. It records that range root, the nonterminal
constructor tag and the zero-based position of its recursive child.
The other field holds the word. This is an observation of the same
image as the execution conjunct and can coexist with a count.

The kernel checks that narrowing the emitted words to eight bits,
widening them back to 64 bits and rebuilding the constructors around
the unchanged terminal gives exactly the returned image. The general
`imageFromBytes` lemma uses the reversible view and induction over
the words. At each cell the range proof justifies the conversion.
Ingestion reconstructs the equation from the member and its reference,
checks the field order on arbitrary constructor arguments and requires
the range and reconstruction dependencies. A proof using nine bits
does not establish the requested observation.

For example, `literal_run.hl` recovers normalized octets through the
retained writer and reader. In `headers.hl` the consistency masks fit,
while the lengths may exceed 255. A terminal can still carry a wide
status or code. The field gives no evidence of a physical byte buffer,
a capacity argument, allocation success or a store. A partial binding
keeps its original member scope.

A straight-line map with several input or output words can instead
use bit comparison. The source projection reduces pure helpers by
definitional conversion and preserves every slot index, including
the position of the child. It admits constants, input words, bitwise
Boolean operations and fixed shifts below 64. Each source field has
a limit of 256 expression nodes after conversion. The existing
normalization budget also applies.

The kernel checks the linked plan for each constructor against the
exact tag and ordered list of field expressions and child positions.
It translates the actual loads and word operations to typed circuits.
A product by a power of two becomes a shift. A product by one plus a
power of two can duplicate a field only when the checked mask fits
strictly below that power. The proof then establishes disjointness
before using bitwise OR. `HaleIR.Bits.alike_sound` compares all 64 bits
of each word for every assignment of the input bits they use. Its
limit of twelve input occurrences per pair of wires still applies.
Unsupported plans, overlapping copies or a failed comparison cannot
supply this evidence.

The ordinary recursive image and composition rules still require
the complete output, recursive result and copy. The same check covers
readers on arbitrary inputs, including malformed values that no
conforming producer would emit. The theorem does not establish byte
alignment of an external input stream or the memory and stack premises.

A constructor map can also write a final record and a closed child
when the input constructor has no fields. The frame checks all four
allocation identities, both layouts, the connecting pointer, the
contents and the copy of the entire suffix. This rule cannot replace
a recursive call on an input child.

A recursive step may construct several consecutive records per input.
For straight-line word fields the checker evaluates the linked stores
symbolically. It consumes exactly the writes of each distinct wrapper
and payload, follows the child pointer in source order and requires
the final link to be the recursive result. The bound on this traversal
is the number of writes in the frame. The induction still quantifies
over inputs of arbitrary finite length.

The parameterless form of a `composed-recursive-image` binding applies
to a projected member whose result is exactly `g(f(x))`. Both functions must have retained
entries and checked copy helpers. `HaleWasm.Heap.Spine.Composed`
relates input and output when one intermediate image is both the
complete result of the first invocation and the input of the second.
The compiler proves both component maps on arbitrary inputs, including
inputs to the second map outside the range of the first. The intermediate
result must remain live, immutable and available to the second invocation.
All other frame assumptions apply separately to both calls.

The binding records the final worker, symbol and copier and the same
three fields for the first stage under `prior`. Ingestion checks the
two projected function identities, their order in the member's
equation, both component inductions and their copy dependencies.
The two image functions at the boundary must agree definitionally.
Every member needs its own composition proof. This establishes a
sequence of entry invocations. Reachability, routing by an actual
caller, a separately retained wrapper or fused code require their
own proofs.

If only a proper subset of the recursive image members has an entry
proof, `artifact.partial_groups` can record that subset separately.
Each record contains the claim `ordinal`, the checked `members` and
the remaining `unbound` pairs of function and structural member
indices. Each checked member uses its position in the original group,
its own entry, and a `c_N_fF_member_bytes` theorem over all inputs.
The usual signature, image, component and reference checks apply.
Ingestion checks the union of the two disjoint lists against the
complete group and reference in the imported `ReturnsLike` type.
A missing identity, a changed function index or a role substitution
invalidates the inventory.

The claim row in the ingestion report retains `partial_group`. This
evidence contributes no binding, linked claim or public linked alias.
The ordinal remains model-only at group level. A closed command proof
and a checked member cannot discharge an unbound member's obligation.

For `g(f(x, w), w)`, the projection must pass the entire vector of
word parameters `w` in order to both functions. The positive counts
`prior.forwarded_words` and `forwarded_words` must match.
`HaleWasm.Heap.Spine.ProcessBoth` requires two finite executions with
that vector and one common intermediate image. Each step decodes all
registers symbolically. Each recursive invocation gets the argument
vector computed by the linked body. Arithmetic wraps at 64 bits.

A second worker may rely on a fact about its input. For a shared test
against a constant, the producer must return the terminal constructor
whenever the tested word equals that constant. The compiler proves
this from every producer equation. The consumer induction reinstates
the implication at every recursive call, using the branch conditions
on the updated word. The importer checks the consumer theorem on
the producer's actual result and both inductions against the linked
entries. No extra precondition reaches the caller. This rule gives no
guarantee for the consumer on unreachable inputs or for a worker
specialized to one caller's fixed register values.

A Wasm32 `recursive-scalar` binding proves a scalar query on the live
image returned by a retained producer. The projected application must
be `q(f(x, w[i₁], …), w₁, …, wₙ)`. The nonempty `prior.arguments` list
stores the producer's input positions in call order, numbering the
constructor input 0 and the public words 1 through `forwarded_words`.
The `copier` belongs to the producer. The query returns one word.

`HaleWasm.Heap.Spine.ReadAfter` requires one common image for the
producer's `Processes` proof and the query's `ReadsWords` proof.
The query induction checks the tag, layout, signed comparisons and
entire word vector against the decoded instructions. A recursive call
must read the child and return its result unchanged. Ingestion checks
the source composition on open variables, both signatures, the image,
the copy and the resulting observation against every declared member.
All words use the existing 64-bit semantics. The entry assumptions for
live immutable values and successful allocation still apply. Selection
and argument setup by a caller are separate obligations.

A checked paired call may have a separate worker proof in
`artifact.parser_results`. Each `parser_execution` root relates the
two argument images, in order, to the image of the projected function's
return. A worker can inspect both tags and head words. The Wasm reader
keeps separate result slots for repeated calls, checks the actual child
pointer on recursive descent and follows the returned reference through
construction and copying. Every reached call needs its own execution
derivation, including a call whose answer is ignored by the next worker.
The existing immutable input, private symbol and arena assumptions apply.

The `all` domain covers two independent finite input spines. In
`empty_first_or_short_second` the first input is empty or the second
has at most one cell. This includes the recursive path through a short
block with arbitrary fuel and arbitrary head words. A nonempty expansion
of a whole octet already exceeds the short tape bound. The result
therefore gives no general parser guarantee for such packets. Ingestion
checks the frame's parser, projected symbols, ordered targets, domain,
images and result type.

Optional `prefixes` on a worker give independent results over longer
second inputs and arbitrary finite first inputs. Each `parser_execution`
root states the exact spine, word guards and source result checked by
ingestion. A `closed` prefix ends at the stated cell count. An open one
has an arbitrary finite tail. Each deeper load needs the preceding
cell's child, the right offset and width, and a matching layout. A final
opaque pointer can be passed to another worker but cannot supply a field.
The call's actual word registers and the returned constructor must agree
with the projected computation even when optimization drops a constant
argument.

For the retained compression headers this covers exactly two words,
a reserved block type (both type words nonzero), and a final fixed
block whose first symbol ends the block. In the last case the first
three words are 1, nonzero, 0. The next seven words must give zero
under the wrapping 64-bit fold `p * 2 + word` from zero. The recursive
padding worker runs on the remaining tape with seven positions free.
For example the little-endian bit expansion of octets `03 00` has six
padding positions left to consume. With a nonempty first input the
worker returns `End` for up to seven remaining words and `Trailing`
for more. The theorem quantifies over words, without presuming they
are bits.

An optional `reader` provides three further worker roots. The recursive
one is conditional on `Accepts`, a predicate over the unread tape,
counter, accumulator and flag. At each cell a proved transition equates
the projected step with the decoded instructions. `Accepts` follows
the actual tail and surviving registers on a recursive call. Ingestion
rechecks the transition, both predicate equations, argument positions
after specialization and the result of each invocation. A returned row
with a child must use the checked recursive result or the actual unread
pointer, and its copier must preserve the child image.
The `unit` root starts that reader with the projected initial words under
the type guards. Its `final` root additionally requires the selecting
first word and covers any finite fuel, including empty fuel.

For a fixed compression block this includes arbitrary finite sequences
of eight- and nine-bit literals, cuts within a symbol, reserved codes,
and a final end marker followed by padding or excess input. A nonfinal
end marker returns the exact unread tape at the single-block worker.

An optional `reader.tokens` records a second reader, unit and final
worker. The caller supplies the initial counter and accumulator.
The worker covers all finite tails starting from that state, including
cuts within extra fields, reserved codes and the end of input. The
decoder checks the linked scalar helpers and the ordered calls that
prepend copy rows to the recursive result. Decoding a copy does not
establish that its history exists or that a later operation applies it.

The optional `blocks` worker composes the unit with two checked
traversals. It executes both calls made by the strict nonfinal arm.
The suffix traversal reads the boundary child of the second result.
The recursive call takes exactly that tape and the tail of the fuel.
The join traversal consumes the first result and this recursive reply.
It preserves literal and copy rows, substitutes the reply at a boundary
and keeps a prior terminal on failure. The proof checks both traversals
on every constructor, including their return copies. All recursive
steps consume one fuel cell, even on malformed input. For a packed
nonfinal block the source proof identifies the suffix after the header,
tokens and end marker, with no byte alignment step.

The `_blocks` caller uses the very same expansion for fuel and input.
Its inductive premise admits a fixed final block, a fixed nonfinal
block followed by an admitted suffix, or an existing checked short
or rejected header. This also covers a truncated stream ending on
two bits between blocks. A final end marker with more than seven
remaining bits returns the actual trailing-input result. Stored and
dynamic block execution, unrestricted parser correspondence, external
input mapping and physical stores remain open. None of these conditional
roots changes a binding or the linked claim count.

A structural worker with a proved call invariant can have a retained
word helper even when its whole frame cannot yet be read. The optional
`artifact.word_helpers` array inventories these proofs separately.
`ordinal`, `structural_member`, `structural_worker` and `structural_helper`
identify a projection and a direct helper call in its worker. `arity`
counts only the ordered word parameters, excluding the arena. The
supported source expressions use word arguments, literals, addition,
subtraction, multiplication, bitwise AND, signed remainder by a positive
literal and calls to helpers in this fragment.

The `word_execution` root checks both directions of the correspondence
between a result of the source `Runs` judgment and the scalar result
of `act` on `readWords` for the same arguments. The reader resolves
the actual symbol and signature. A remainder appends one temporary
after the initial arguments or earlier temporaries. Each instruction
therefore reads exactly the operand positions that its own plan uses.
Ingestion checks the source projection, direct call evidence, symbol,
signature, metadata and full result proposition in the owning package.

A recursive worker reserves slot zero for its input field, including
on a nullary constructor. Only a known phase is omitted from the word
vector. Signed remainder instructions append temporaries after all
live words. A zero divisor or an unsigned remainder cannot stand in
for a signed step. The reader checks each terminal tag and branch
separately, including masked comparisons on shifted fields.

An inlined helper may create a child of the current active scratch
arena. The child inherits the setting and must be released before its
parent. A nested creation without a setting is allowed only when the
next event releases that exact unused handle. These checks rely on
the same noninterference assumption as other arena operations.

The guarantee assumes a validated module with faithful private names,
a live arena, sufficient resources and successful noninterfering scratch
operations. No source call site is credited by this inventory. A claim
about the worker still needs independent evidence of its linked calls,
arguments, state changes and result. A separate claim on the helper
itself keeps its own entry and binding.

The optional `artifact.state_updates` array records a retained history
update reached from the same structural worker. The `update_execution`
root pairs source execution with `HaleWasm.Heap.Spine.Updates` on the
same arguments and complete result image, for arbitrary well-formed
histories. The source arity determines the required evidence.

A direct prepend (arity 2) takes a word and a history. It computes a
head from the word and links the original history as its tail. The
checked action has no forwarded control word. The proof requires the
linked copy of the entire new row and tail. The history entry names
the prepend itself. Both `pass` and `pass_symbol` must be absent.
Ingestion requires a binding for the enclosing worker and checks the
member, worker and update calls in the same source projection.

A worker can inline a direct prepend in a branch without a lookup
and call the retained update elsewhere. Each transition must follow
the action decoded from that branch. For an inline row, the proof uses
`Calls.prepend` with the actual tag and head, the original history
as tail and the checked copy of the complete row. The copied image
must feed the recursive call. This step gets no credit for a helper
invocation. A named call requires `Calls.update` and the execution
theorem for its exact arguments. The binding still requires a retained
update entry. A fully inlined update with no entry remains unsupported.

A guarded prepend (arity 3) also takes a control word. Its reset path
returns the empty constructor even on nonempty input. On the other path,
the source branch excludes the reset value, discharging the input
condition of a guarded recursive pass. The proof checks the actual
pass arguments, each recursive transition, the new head, the link to
the pass result and the copy of the entire constructed value. The word
calculation uses wrapping 64-bit semantics. Ingestion checks the worker
and helper identities, pass, copier, layouts, originating calls and
proof dependencies. The usual live immutable input, private symbol,
stack, memory and arena assumptions for recursive maps apply. This
component gives no linked credit to its caller or to a length bound.

A Wasm32 `stateful-recursive-image` binding connects a whole
structural law to a retained worker over a finite constructor input,
a history and word registers. Its `state` record identifies the query
(index, symbol and arity), the history family and any additional child
families. The worker receives the input, the first forwarded word,
the history, the other forwarded words and any literal suffix in
`initial_words`. Entry arity excludes the arena and includes both
constructor pointers.

An empty initialization uses the constructor in `state.empty`.
For caller-supplied history, `state.argument` identifies the
zero-based source slot 2. The proof then quantifies over the caller's
entire history. It excludes an empty seed and a literal suffix. A
unary recursive constructor carries just the child pointer at offset
4. A constructor with a word before the child uses offset 12 instead.
In both cases recursion must consume that child.

A named update uses the `update_execution` root. A guarded stream also
identifies the `word_execution` root of the same member and worker. For
a direct prepend the `word` key must be absent. The checked frame then
has an empty word helper name and zero helper arity. For a worker with
caller-supplied history the optimizer can inline every prepend. In
that case `state.inline` identifies the source helper and the retained
history copier and its proof. The worker must construct the row, store
the checked head and tail, and pass the copier's result to recursion.
A direct prepend stores the old history pointer as its tail.
No separate update invocation is certified.

A retained wrapper can first prepare the supplied history with a
recursive pass. Here `state.start` binds the wrapper, preparation
and trim symbols, the shared control slot and the reset constructor.
The member theorem uses `HaleWasm.Heap.Spine.Starts`. It checks the
caller's instructions, the preparation on the original history, the
worker on its exact result and the final output copy. Each inlined
prepend in this path must store the result of the trim pass as its
tail. A recursive branch must prove that the control excludes reset
before applying the guarded pass.

The worker theorem uses `HaleWasm.Heap.Spine.Streams`. Its
induction covers arbitrary histories and word registers on each child.
For each constructor the kernel checks the decoded plan against
the supplied bytes, including the returned tag
and every field. `Calls` checks the ordered calls on each taken path.
Repeated queries use identical arguments on the same immutable
history, even after the next history has been computed. Only that
update result may feed the recursive call. When a source guard selects
a query result or a sentinel, the same selection must hold for the
output and the operands of the corresponding update. Inlined word calculations
are checked in the worker plan. A retained word call requires a proof
of its result at the actual operands. The resulting output includes
the complete copied tail and the terminal status. A terminal input
may carry an unused child from another family. Ingestion reconstructs
that child's image on open variables as well as the worker layouts.

The binding assumes a validated module, faithful private names, live
immutable input images, sufficient stack and memory, and successful
fresh, aligned, disjoint allocation and noninterfering arena operations.
It leaves entry selection, setup of inputs to the bound member and
resource costs open. A separate capacity theorem is needed for a
numeric output bound. Neither component inventories nor closed
command observations can establish this binding.

A Wasm32 `initialized-recursive-image` binding uses the same frame
interpretation and assumptions for a retained recursive worker. The
source member must be a single application of the worker to the
unchanged input, zero or more word parameters passed through in order,
and a contiguous block of literal initial words. The binding records the
member, the worker's index in the projected equations, the worker's
actual linked symbol and the initial words in order. When present,
`forwarded_words` counts the universally quantified words. The
constants follow those words unless `initial_offset` specifies how many
forwarded words precede them. Zero places the constants immediately
after the input. Only an initialized worker with at least one trailing
word may specify this offset. The linked entry's `forwarded` field
counts the leading words. Ingestion checks the tuple entry against the original
function on arbitrary arguments, including the forwarding order. Entry arity
counts the input and all those words. The membership identity still
belongs to the source member. An inlined wrapper has no linked symbol
here. This proves the worker at that initialization, leaving the
caller's setup and any exported invocation to their own proofs.

`StructuralState.lean` gives the relation `HaleWasm.Heap.Spine.Processes`.
The first initialized word selects a control state. Discovery follows
literal successors, closed wrapping increments and decrements, and
conditional selections of literal successors to a fixed point within
the structural case budget. For a computed selection the compiler
proves that the original expression returns one of the discovered
values and applies the corresponding induction hypothesis. Each
reachable state gets an induction hypothesis for every value of the
remaining registers. For every input constructor the proof checks the
actual linked next arguments, branch decisions, completed output
fields and copy. A step may stop, pass through the child's result or
add a constructor to it. Both recursive steps require a call on the
input tail. No branch may omit a register update or silently use the
value observed in a closed command. Ingestion checks the initializer
against the imported source definition and checks that the induction
depends on the copy proof. Composed wrappers, missing worker arguments
and control graphs outside the budget remain outside this rule.

For conditional control flow the compiler can reduce the closed
stage plans together. A kernel decision checks their equality to the
stages decoded from the module. Every transition then selects its
own input constructor and control word from that equality. Signed
remainder instructions require a nonzero literal divisor. The proof
evaluates the actual dividend over the current word environment and
appends the signed result at the checked temporary index. A later
operation may read that result. Unsigned remainder cannot substitute
for this instruction. The word proofs also check guarded mask
simplifications and disjoint addition against the emitted bit operations.

A `composed-recursive-image` binding with `structural_adapter` uses
this initialization rule at the second stage. The adapter must call the
worker on the unchanged intermediate value, any forwarded words
in their original order and the exact `initial_words`. `HaleWasm.Heap.Spine.ProcessAfter` connects the first
map to that worker. The importer also checks the intermediate image,
the literal arguments, the adapter's position and the induction for
the worker. For disjoint low and high fields the comparison proof can
move a low mask across an equality by complementing only the low field.
It must prove that the mask is smaller than the high field's place value.

For a writer with retained prefix helpers, `prior.helpers` lists the
projected function indices and private symbols in dependency order.
`StructuralBuilder.lean` defines `HaleWasm.Heap.Spine.ProcessWrites`.
The intermediate image produced by `Writes` is exactly the input to
`Processes`. At a terminal input the helper receives a checked nullary
constructor. At a recursive input it receives the result of the writer
on the immediate child. The linked dispatch must select the specified
helper and word, then copy that helper's result. The argument and
branch tests may factor through a checked finite word mask. The
induction still quantifies over every word and arbitrary finite tails.

Each retained helper must resolve to a distinct entry with an arena,
a word and a suffix pointer. Its checked operations prepend a constructor,
copy the current suffix or call another checked helper with that suffix.
Every written record must satisfy the constructor layout and every copy
requires a proof over the full intermediate image. A specialized helper
needs correspondence only at its actual arguments. The caller proves
the check there, including nested invocations. The importer checks each
helper theorem against its source function and linked index, its use in
the writer or another reachable helper, the ordered symbol list and both
stage signatures. A missing helper or an unverified operation supplies
no universal binding. All intermediate images must stay live and
immutable while used.

With `--lean-derive`, an initialized reader with a single forwarded
capacity can also acquire a `reader_comparison` on its binding. The
reference must apply the declared observer to a full reader on the
same input and the unchanged public capacity. Both readers must have
the same input and result families. The compiler checks the full
reader's independent initialization, retained worker signature, phases,
layout and copier using the same transition rules as the bounded reader.

For each input and word budget the additional theorem gives both
`Processes` results. The first is the full reader's image. The second
is the image obtained by applying the projected observer to that
reader's value at the same budget, with span at most the unsigned
budget. The observer therefore determines the treatment of partial
output and every terminal. Ingestion checks both direct dependencies,
the observer and adapter applications in the reference, the argument
vectors, images and the type of the combined theorem. This is additional
evidence for the same claim. A missing full reader symbol leaves the
bounded entry proof available. A decoded transition that disagrees with
the proposed comparison fails replay.

The comparison concerns independent calls under the entry assumptions.
It provides no invocation of a linked observer, no requirement to store
both outputs simultaneously and no equality of unrelated side effects.

A writer that carries words through recursion records a `frame`
on its own binding or a `prior.frame` when followed by a reader.
It identifies the projected worker and terminal helper, their retained
symbols and the complete vector of initial words. The worker consumes
the immediate child and supplies its full successor vector. Each leaf
calls the terminal helper on the projected arguments. A register stays
fixed at its initial value only if every recursive branch forwards
that same position. Induction quantifies over the input and the
remaining registers. In particular, specializing an initialized flag
provides no theorem for arbitrary flags at a private entry.

`Seeds` and `Folds` connect the emitted words, their order, the whole
suffix and every intermediate and final copy to the decoded functions.
`Wraps` checks a retained writer initializer. A
`wrapped-recursive-image` binding compares the complete output of this
entry to the projected reference for every finite input. Its public
symbol has one input. The worker named inside `frame` also receives
the recorded words. Ingestion requires the wrapper call, the worker's
terminal call, the initial vector and the copy proof for the result.
This binding observes the writer directly and supplies no decoder,
caller or physical byte-buffer guarantee.

An opt-in `writer_size` on the structural projection gives a
natural-number equality for the entire result. If all recursive arms
emit the same number of cells and all leaves have the same span, the
size is `inputSpan * per_element + overhead`. Each input step consumes
the immediate child. The overhead includes the initial prefix, terminal
helper and any additional leaf cells. Deep copies contribute no new
logical elements. A nonuniform traversal retains its original refinement
without this equality.

The compiler checks the equation by induction on the projected function
and transfers it to the reference through the proved member equality.
The model's byte adapter applies at this exact size. With `byte_fit`
true the proof supplies `Ready`, including the range of every word. With
`byte_fit` false it supplies only `Provides`, which requires byte fit
before publishing. The destination still has to satisfy `Fits`.
The count never wraps at a word or address boundary.

A retained direct writer can carry the same size theorem as an
additional conjunct of its existing binding. Ingestion checks the
constructor equations for both spans and the output words, the selected
member and reference, the coefficients and the precise adapter contract.
The model theorem alone gives no target credit. The number of emitted
cells does not bound the cost of intermediate copies or certify stores
into caller memory.

`ProcessWrapped` passes its
exact output to `Processes` for the reader. This composition assumes
that the caller selects those entries and preserves the intermediate
image. If the source constructs a prefix directly in the caller,
`prior.frame.reader_symbol` identifies the reader and the binding's
symbol identifies the caller. `Pipes` checks the actual writer call,
prefix operations, reader arguments and copies through the caller's
return. No separate entry is attributed to the inlined prefix.

The importer checks the worker and terminal against the original
source dependency edges, retypes the initialization and both stage
proofs, and checks the images, layouts, copy proofs and ordered words.
A closed decoding equation may be reused within one module for
identical entry data and identical stages. Lean checks the equality at
each use. The inductions and reference comparisons remain specific to
each projected law.

The emitter proposes closed transition plans by reduction. The kernel
checks up to 16 plans in one list equality so the transitions share
the work of decoding the linked body. Each transition projects its
own equality at the corresponding index before evaluating the plan
on arbitrary register values. The grouping limits the size of a
single check and leaves the input domain and reachable states unchanged.
Word rewrites include disjoint insertion
by mask and shift, and the effect of flipping the sign bit on signed
comparisons. No sample of accumulator values defines the domain.

If the original law has a sequence bound on a forwarded word, the
binding's `capacity` names that theorem. The linked conclusion includes
the same output's nonterminal count bounded by that argument interpreted
as an unsigned word. A terminal result itself consumes no slot. The
separate model adapter's byte-range and buffer premises remain in
force. There is no credit for writes into caller-owned storage here.

An `accumulating-recursive-image` binding describes a worker with two
constructor arguments followed by `forwarded_words` scalar words. The
first argument drives the recursion. The second holds an immutable
list. Both initial images are arbitrary and every referenced suffix
must remain live. The binding's `query` names the projected function,
linked symbol, theorem and zero-based index of the scalar key in
the original argument list. A capacity position uses the same numbering.

`StructuralAccumulator.lean` defines two relations. `Reads` checks
the query on arbitrary states and keys by descent through the list.
Its result may replace the value of an actual call only at the
current state and the same key. `Accumulates` checks the worker by
induction on its primary input, generalizing over all states and
registers. A step may return a terminal record or emit a record and
recur on the immediate child. The recursive call must use a fresh
checked state record with the old list as its tail. Its tag, value
and remaining arguments come from the linked instructions. The
output and the new state need not use the same word. The proof
checks the copier on the entire result. The word rules include
the equivalence of retaining all bits under a low mask and an
unsigned upper bound for that mask.

Ingestion reconstructs all three images and their layouts and checks
the original tuple entry, the query theorem and dependency, the
argument positions and any bound on the returned sequence. Erased
arguments, mutations of existing history cells, alternative links,
multiple independent query keys and unverified lookup bodies are
outside this rule. The constructor-frame assumptions continue to
apply. No placement in a physical sliding window follows.

When other evidence binds and the command cannot be followed,
`coverage.open_command` gives the reason. When the command is the only
possible evidence, that reason is an error. `ingest-lean --package`
also checks that the linked run uses the listed calls, that
`command_calls` is about the claim's own source command, and that the
printed line depends on both.

Each row of `artifact.command.storage` gives byte offset and width pairs
for one receiver. Signed slots come first in declaration order, then
adjacent scalars in name order. The observation includes every field in
the row, even if the signed arithmetic ignores it. Loads must recover
the entire scalar. A partial pointer read fails replay.

For Linux x86-64 and macOS ARM64, the object reader maps `main`, local
definitions, immutable literals, TLS slots and PLT or Mach-O imports.
For Linux x86-64 initial-exec TLS the reader accepts aligned, protected
global offset table (GOT) slots with an explicit zero-addend
`R_X86_64_TPOFF64` relocation for `lotus_wait_frame` or `lotus_domain_now`.
The dynamic symbol must agree with the linked TLS definition. The
64-bit word is the symbol offset minus the aligned size of the ELF TLS
block. Lean computes the RIP-relative address, reads the word at that
slot and checks the resulting thread-relative access. An unknown slot
or a partial read supplies no offset.
Lean follows the executed path from entry through return within a
4096-byte window and a 1024-instruction budget. It tracks register
clobbers, memory accesses, condition codes, stack alignment at call
sites, the platform variadic print convention and restoration of the
caller's frame. Every call discards the stack bytes below the stack
pointer at the call site. On x86-64 these include the return address
that CALL stores, so a value left there by a push and pop cannot be
read back afterwards. The private string entries follow the same rule.
On ARM64 a 64-bit LDAR must read a known aligned word. In the
quiescent command model the acquire operation observes that word.
This check gives no guarantee about concurrent writers. An ARM64
32-bit register move zero-extends the low word of a known integer
and refuses a symbolic pointer or runtime handle.
On x86-64 a zeroing XORPS establishes 16 zero bytes
in the destination register. A wider vector store must establish that
its upper lanes were also cleared.

On Wasm32 the checker executes up to 256 instructions in the exported
wrapper. It tracks the origins of both parameters and the command's
return value through locals and the operand stack. The wrapper must
invoke a checked constructor tree once, call the command with the
original arguments in order and return its exit status. The constructor
reader has a depth budget of 256. The command body has a budget of 2048
instructions. The host invokes `main(0, 0)` on a fresh instance.
An exported `_hale_start` may exist
but has not run. A start section is refused. Replay collects the byte
ranges that constructors can write across branches and nested calls.
An overlap with the format string or input literal, including the
terminator, prevents replay. Writes to initially zero memory leave
those bytes unknown until overwritten by a known store. The host
print result is opaque and must be dropped immediately.

All three check the ordering of root and queue setup, eager release,
balanced subregions, matching quarantine and deferred release of
private receivers in reverse order, root destruction and queue teardown.
The checker assumes a valid image, sufficient stack, successful runtime
and host calls, and a quiescent process. Observers, reclamation work,
background workers and external inputs must be absent. On Linux x86-64
the loader must resolve the TLS symbols to the executable's definitions,
populate the initial-exec GOT slots with the specified thread-pointer
offsets before entry and preserve them during the command. Runtime services
are interpreted by their contracts. In particular they must preserve
private fields, respect the ABI and produce no extra output. The proof
does not establish the runtime implementations, loader behavior, host
formatting or equivalence under other schedules. An unrecognized
executed instruction, unknown call, exhausted budget or mismatched
observation prevents the linked theorem from checking.
`HaleCommand.transfer` carries any predicate on the source observation
to the result of this replay. The coverage report counts checked
commands separately from whole-program proofs.

### Linked progress and field representations

A source ranking or nonblocking dependency closure can select a private
entry even when its return value cannot be expanded. The linked decoder
must recover a terminating host-free expression. The target theorem
proves successful return from every live ABI frame with the required
arity. This can certify a loop optimized to a mask and comparison. A
remaining machine loop needs additional evidence. A progress proof
alone gives no equality of the returned value.

A separate value projection keeps the comparison, decrement and exit
expression for each ranked call. `HaleControl.remaining` computes the
result by well-founded recursion over the unsigned measure. A literal
exit returns that literal for every input. When a loop subtracts two
while the signed counter is at least two and returns the counter, the
result is the input for signed values below two and the remainder modulo
two otherwise. Lean proves the corresponding mask identity on all 64-bit
words. Refinement checks the decoded expression at the loop entry and
again after inlining into a supported caller. Changing a base case can
preserve termination while violating this second theorem.

For a primitive unsigned lower bound, lowering retains the private field
read used by the receiver. The operation loads through the actual LLVM
struct and zero-extends to a word. No caller is required for a property
of the representation. The model independently derives the aligned
offset from the pointer width, slot permutation and physical widths of
the preceding scalar fields. Unknown prefixes are refused. Lean decodes
the target load and checks the address, width and extension. Its theorem
quantifies over arbitrary byte heaps at aligned, live receiver addresses
and proves that replacing a disjoint byte interval preserves the read.
The theorem assumes available storage and does not certify every caller
or the allocation of the object.

The keyed dispatch ABI passes the payload size as a 64-bit integer
on both targets. A Wasm32 pointer-sized size parameter would give
the callee a different signature and can produce a trapping link stub.

### Receiver storage and runtime calls

`hale-receiver-v1` adds named unit methods to the integer entry profile.
Hale shares the access-frequency field permutation between lowering and
the state projection. The manifest gives byte offsets in declaration
order. The decoder accepts distinct aligned eight-byte cells after the
arena pointer, including its padding on Wasm32. It reserves the receiver
argument, rejects an access to the header or an unknown address, and
forwards each decoded store to later loads. Supported instructions include
scalar loads and stores, integer updates, signed comparisons, selections
and a branch over a store. ARM64 also accepts a pair store with two
valid destinations. These are bounded decoders. A new instruction
sequence needs a checked interpretation before it can pass.

On Wasm32 an integer method starts with its receiver in local zero.
The typed local and operand stacks retain the receiver's identity across
moves. An untouched i32 temporary cannot address a field. Empty blocks
can nest, and a branch selects a continuation by its label depth. For
each conditional branch the reader executes both continuations through
the method return, then selects each resulting field with the decoded
test. Later stores and loads see the earlier writes along their own
path. The reader permits six conditional branches per path, with the
body length bounding the number of instruction steps. This checks the
whole vector of field updates even for a claim about one field.

* `update_lL_mM` equates the resulting vector with the composed source
  assignments for all input words. `commit_lL_mM` applies it to a live,
  aligned receiver of adequate capacity in the target address space.
  The representation of the receiver, exclusive access during an update,
  disjoint runtime storage and absence of foreign writes are premises.
* `storage_lL_mM` reads the arena header and input words from the same
  little-endian byte heap. A retired receiver, mismatched handle or short
  allocation fails the readiness check. The target pointer width,
  alignment and intervening scalar widths determine the offsets. After
  the commit the header remains valid, reading back each updated field
  yields the expected word, and every disjoint span retains its contents.
* `exchange_lL_mM` allows a second decoded invocation on the same heap.
  Each call must leave the other's input fields and header untouched.
  The two serial orders then have equal outcomes, including rejection.
  Different object names alone establish no separation. This theorem
  concerns commits and gives no atomicity guarantee for racing stores.
* `dispatch_lL_mM` composes the method with the decoded
  `lotus_set_caller_arena` setter. The native check uses the resolved
  thread-local operand. The Wasm check requires an aligned, in-bounds
  slot in linear memory. The theorem models a caller performing the
  setup. It does not establish that every caller executed it.
* `c_N_lL_bytes` proves an invariant by induction over the model's
  initial states and the decoded method transitions. `preserves` checks
  every source write and independently proves its relation at each
  method commit. Intermediate machine stores can be reordered or fused.
  Construction, concurrent observers and interruption mid-update are
  outside this theorem.
* On Wasm a claimed receiver method can outlive all its callers.
  A private linker root retains the actual arena setter in that case.
  Its compiled object has a distinct runtime cache key.
* For a supported `linearizable` claim, the linked theorem connects
  the decoded one-field commit to the reference function and applies
  the history theorem for arbitrary serialized commits. `HaleHistory.realizes`
  executes those calls on the actual projected bytes, reading each prior
  commit's heap. For every ready starting state the trace agrees with the
  reference, respects real time and leaves disjoint bytes unchanged.
  Exclusive access and the serial runtime contract remain assumptions.
* A private value entry with a counted loop can lower to arithmetic
  around a subregion. On Wasm32 the interpreter resolves the names and
  signatures of `lotus_arena_create_subregion` and `lotus_arena_destroy`.
  It follows the parent and child through locals and the operand stack,
  requiring one creation from the parent and one release of that child. `scope_F` composes
  evaluation with a fresh child and its matching release. It restores
  the parent region stack under successful, serial runtime contracts.
  Allocator internals, out-of-memory behavior and scheduler behavior
  remain assumptions. The contracts do not justify timing or isolation
  claims. Linux x86-64 and macOS ARM64 follow such an entry as a tree
  of events and state `scope_F` for it too. The other native targets
  leave it unbound.

### The parts of a linked proof

The linked proofs below, of a `refines` claim, of an entry in a scratch
subregion, of record state, of a method's model step and of a session
handler, have four parts, and each is named apart from the others.

* The **reference** is a term of the application model. It comes from
  the source and is the same for every artifact built from it: the
  reference function's typed body for a `refines` claim,
  `transition_lL_mM` for a method under a state claim, `method_N` for
  a method with a model step, and `HaleSession`'s worker for a keyed
  handler.
* The **obligation** is a statement that relates a run of the linked
  code to the reference: `HaleReference.Computes` for a `refines`
  claim, `HaleTrace.Scratch` for an entry in a scratch subregion,
  `HaleTrace.Realizes` for a method under a state claim,
  `HaleTrace.Answers` for a method with a model step, and
  `HaleTrace.accepts` with `run_serves` for a keyed handler. It names no instruction, no analysis and
  no target, and it covers what a run does that an observer can tell:
  the word it returns, the state it leaves, the calls it makes with
  their arguments, their order, and whether it returns.
* The **discharge** proves the obligation for one artifact. Today it
  is an instruction reader and an analysis with a soundness theorem,
  evaluated by the kernel on the linked bytes.
* The **trusted base** is what the obligation takes without proof. The
  reader's translation of each instruction is one part. The
  representation is another: it says where the model's state and
  arguments are in the machine. The third is the platform's calling
  convention for every routine the code calls: the routine returns to
  its caller, and it leaves the callee-saved registers, the registers
  the caller saved on its stack and the return address as they were.
  A record method's reader is also told which routines the method may
  call, the arena routines, and takes it that each has its arguments
  in registers: across a call to one of them a word the method keeps
  in its frame is still there, unless an address in the frame was
  handed to a call or stored to memory before. An x86-64 method spills
  to its frame across these calls where an ARM64 one has a register to
  spare, so without this the first is not followed.

The trees are defined in three files. `Events.lean` has the tree, its
terms and `Tree.run`, which is what a tree means: the events of one
execution and how it ended, for one state of the registers at entry
and one answer to every load and call. `Tree.value` is the word a
returning run leaves in the return register. Nothing in that file
reads an instruction, and every obligation above that mentions a tree
is a statement about `Tree.run` and `Tree.value`. `NativeEvents.lean`
has the x86-64 and ARM64 readers that build a tree from linked bytes.
`Trace.lean` has the session protocol and its check. `Record.lean` and
`Reply.lean` have the analyses of a method's tree and what they owe,
and need nothing of the session protocol. A reader for another target
has to produce a tree and nothing else.

Another compiler, another optimization or another target changes the
bytes the discharge is run on and nothing else. Two artifacts that
share no instruction meet one obligation or are refused, and the tests
hold x86-64 and ARM64 builds of one method to one transition. Checking
an artifact that some other tool produced needs its symbols and a
representation for it. The compiler supplies the representation today,
from its own layout and calling convention.

What the obligations do not yet cover is failure in a method, since
`Realizes` requires the run to return, and anything the model has no
term for, such as a failed publication in `HaleSession`.

### A `refines` claim on linked entries

`require refines(all G, f)` is bound to the linked entry of each member
of `G`. The reference is the typed body of `f` that `HaleIR.Refines`
already names. `f` itself does not have to be linked, and often is not:
the optimizer inlines it or drops it. The obligation is

```lean
def HaleReference.Computes {n : Nat}
    (run : List (BitVec 64) → Option (BitVec 64)) (spec : HaleIR.Expr n .word) : Prop :=
  ∀ ρ : HaleIR.Inputs n, run (List.ofFn ρ) = some (HaleIR.eval ρ spec)
```

`c_N_bytes`, or `c_N_fF_bytes` for a group of several, states it with
`run linked_F` and the reference's body: on every list of arguments the
linked entry returns the word that body evaluates to, under the typed
model's own evaluator. `HaleIR.Inputs`, `HaleIR.Expr` and `HaleIR.eval`
are the definitions the model's theorem uses, not copies of them.

The proof has three steps and none of them is specific to the program.
`refine_F` relates the entry to the member's own model term.
`c_N_model` states that the rendering of that term in `refine_F` is
`HaleIR.eval` of the member's typed body. The model's theorem `c_N`
gives the member's agreement with the reference. `HaleReference.member`
reads it out for one member by its place in the theorem's list, where
each function is named once, which the package decides. A change to a member's linked code
fails the first step, and a change to the reference fails the model's
theorem.

A claim is bound for every member or for none. The binding names the
reference in `reference_function` and `reference_symbol`. A member that
uses a scratch subregion is bound where such an entry can be read, and
the claim is left to its model theorem elsewhere. The statement says
nothing about a member's callers.

`tests/lean/verification/refinement.hl` has two members under one
reference and a third under another, and `folds.hl` has four counted
loops against closed forms.

Wasm32 uses the same member proof, including groups of more than two
functions in model order. The reference is a model definition and can
be absent from the link. Each member needs its own linked result.
A counted loop also has a separate obligation for its region calls.

### Bit operations on a linked entry

A function that only masks, shifts, ors and exclusive-ors is rewritten
freely by the compiler: `bytes` in `tests/lean/verification/lengths.hl`
assembles a word byte by byte in the source, and is five instructions
on x86-64 and three on ARM64, neither of which looks like the source.
`refine_F` for such an entry is not proved by rewriting one side into
the other. The entry's decoded expression and the member's model term
are compared on their 64 output wires.

The decoded expression is a `HaleWord.Expr`, which has `band`, `bor`,
`bxor`, `shl` and `shr`. `HaleWord.Expr.toIR` reads an expression built
from inputs, literals and those five as an expression of the model's
typed language, `HaleIR.Expr n .word`, and `eval_toIR` proves that the
two evaluate alike. A product with a power of two, which is how a
reader writes some left shifts, is read as the shift. The wires are
the model's own: `HaleIR.Bits.route` gives each output bit as a
constant, an input bit, or a gate over those.

The model compares two routes as terms, which is enough between two
expressions it normalized itself. Compiled code does not keep the
order of an exclusive or or of the operands it ors together, so two
wires are compared here as functions. `HaleIR.Bits.same` evaluates both
under every assignment of the input bits either mentions, and
`same_sound` proves that this decides whether they read alike under
every assignment. It is carried out for a pair that mentions at most
twelve input bits between the two, and any other pair counts as
different. `alike` is that comparison on all 64 wires of two accepted
expressions, and what it gives is

```lean
theorem HaleWord.bits_agree {n : Nat} {code : Option Expr} {body : HaleIR.Expr n .word}
    (h : bitsAgree code body = true) (ρ : Inputs n) :
    run code (List.ofFn ρ) = some (HaleIR.eval ρ body)
```

On every input the entry returns the word the model's evaluator gives
for the body. The verdict `bitsAgree linked_F body` is decided in the
kernel. Where the comparison is carried out on every wire it decides:
an entry it takes for different has no other proof, and the artifact
proof is refused. Where it says nothing (`HaleWord.undecided`: the
decoded expression is outside the fragment, for a sum or a choice in
it, or a wire mentions more than twelve input bits), the entry keeps
the proof `refine_F` had before. `refine_F` tries the three in that
order, and a false verdict fails its step so that the next is tried.
The comparison is tried only in a
package whose model proved one of its own claims with a bit
certificate, since it is stated over those definitions.

A 32-bit instruction is read as its 64-bit operation under a mask of
the low half. The readers follow, on x86-64, `MOVZX` from sixteen
bits, `MOV`, `AND`, `OR`, `XOR` and `NOT` on 32-bit registers, `SHL`
and `SHR` of one by a constant, and `OR` and `XOR` on whole registers.
On ARM64 they follow `AND`, `ORR` and `EOR` with a bitmask immediate,
those three and `BIC`, `ORN`, `EON` with a register shifted left or
right by a constant, and the bit-field moves `BFM` and `UBFM`, which
`BFXIL`, `UBFX` and the 32-bit `LSL` are. The flag-setting forms, an
arithmetic shift, a rotation and the sign-extending `SBFM` are not
read.

The Wasm32 word reader follows `i64.and`, `i64.or`, `i64.xor`, `i64.shl`
and `i64.shr_u`. Both shifts require a constant count and use its low
six bits. Multiplication can duplicate a field. For a word masked by
`m` and a factor `1 + 2^s`, the reader checks that `m` and `m << s`
have no set bit in common. Only then can it express the product as
the bitwise or of the word and its shifted copy. The proof of
`product_eval` checks this equality for every input with wrapping
64-bit arithmetic. The instruction trace still counts one multiply.

`lengths.hl` has five such entries under four claims, and all four are
bound on Linux x86-64, macOS ARM64 and Wasm32. These results assume
the instruction semantics of the readers. Bit operations under a choice
in `fixed_codes.hl` and inside a scratch subregion in `tariff.hl`
remain open.

### A choice over a few input bits

`charge` in `tests/lean/verification/tariff.hl` masks a difference to
six bits and returns twice that where it is below 23, and 46
elsewhere. The compiler subtracts in 32-bit registers, tests the
unsigned order and selects, and on ARM64 the other function of that
file tests two bits the source never names. A comparison is not a wire,
so the two are not compared bit by bit, and nothing rewrites one into
the other. They are compared on every value of the input bits they
read.

`HaleWord.Expr.model` reads a decoded expression as an expression of
the model's typed language, with its sums, products and choices, and
`eval_model` proves that the two evaluate alike. Which bits an
expression reads is computed. `HaleIR.Finite.need e d i` is a mask of
the bits of input `i` that the bits `d` of the value of `e` can depend
on. An input needs what is asked of it. A mask by a literal asks for
less, by way of `maybe`, the bits an expression can have set. A shift
moves what is asked. A sum, a difference or a product reaches every
bit below the highest one asked for. A comparison reads both its
operands whole. The computation is proved:

```lean
theorem HaleIR.Finite.need_sound (ρ σ : Inputs n) : ∀ {t : Ty} (e : Expr n t) (d : BitVec 64),
    (∀ i, ρ i &&& need e d i = σ i &&& need e d i) → Alike t d (eval ρ e) (eval σ e)
```

Two inputs alike on the bits needed give values alike on the bits
asked for. `width` is how many low bits of each input the two
expressions read between them, `settles` whether those come to at most
twelve in all, and `agree` evaluates both on every value of them, with
every other bit zero. `agree_sound` follows from `need_sound`, and what
it gives for an entry is

```lean
theorem HaleWord.finite_agree {n : Nat} {code : Option Expr} {body : HaleIR.Expr n .word}
    (h : finiteAgree code body = true) (ρ : Inputs n) :
    run code (List.ofFn ρ) = some (HaleIR.eval ρ body)
```

`refine_F` tries this first for an entry with a typed body, in a
package whose model has typed expressions: one with a refinement claim
or a bit certificate. Where the comparison is carried out it decides,
and an entry it takes for different has no other proof. Where it says
nothing (`HaleWord.unsettled`: the entry was refused, or the two read
more than twelve bits), the entry keeps the proof it had. The verdicts
are decided in the kernel, each failing its step so that the next is
tried. Twelve bits are 4096 evaluations of both expressions, which
takes about twenty seconds.

An unsigned order is read from the carry of a subtraction and from
nothing else. The trace readers keep, beside the recorded comparison,
whether it is a subtraction's (`State.carry`): `CMP` and, on x86-64, a
`SUB` of a literal. A test of a result against zero has no such carry,
and neither is a subtraction of zero recorded as one. The order itself
is written with the signed relations the trees already have: two
halves are compared as the words they zero-extend to, and two whole
words with the top bit of each inverted. The terms of a tree gained
`band`, `bor`, `bxor` and shifts by a constant for this.

The trace readers follow, on x86-64, `AND` and `OR` with an 8-bit
literal, the 32-bit register forms of `MOV`, `ADD`, `OR`, `AND` and
`SUB`, a 32-bit `LEA` with an index register, 64-bit `AND` and `OR` of
two registers, and `CMOVB`, `CMOVAE`, `CMOVBE` and `CMOVA`. On ARM64
they follow `AND`, `ORR`, `EOR` and `ANDS` with a bitmask immediate,
the 32-bit `ADD` and `SUB` of a shifted register, and `CSEL` on `LO`,
`HS`, `LS` and `HI`. The x86-64 word reader follows `AND` and `OR`
with an 8-bit literal as well.

The compiler may remove the choice altogether. `marker` in
`scalar_choice.hl` is one where a bit is clear and zero where it is
set, shifted left by one, and both compilers build it as a complement
and a mask. The two read one input bit and are compared on its two
values.

Both claims of `tariff.hl` and both of `scalar_choice.hl` are bound on
Linux x86-64 and macOS ARM64. Assumed, as for every linked entry: the
reading of each instruction. Not covered: a branch between the two
region calls, which `fixed_codes.hl` has on x86-64, and Wasm32.

### Entries in a scratch subregion

A free function with a counted loop lowers to arithmetic between two
runtime calls: `lotus_arena_create_subregion` on the caller's arena,
and `lotus_arena_destroy` on what that returned. So does one with a
block that returns early, which the model does not mark as working in
a scratch subregion. On a native target the reader is chosen by what
the linked code does: an entry that calls the first routine is read as
a scratch entry and owes what follows, whatever the model says of it.
On Linux x86-64 and macOS ARM64 the instruction readers follow such an
entry into a tree, and the obligation is on the tree's runs:

```lean
def HaleTrace.Scratch (create release : Int) (arena sp : Nat) (regs : List Nat)
    (t : Tree) (f : List W → Option W) : Prop :=
  ∀ e : Env, ∃ more₁ more₂,
    (t.run sp e 0 fun _ => 8) =
      ([.call create (e.reg arena :: more₁) [] (e.oracle 0),
        .call release (e.oracle 0 :: more₂) [] (e.oracle 1)], .ret) ∧
    (t.value sp e 0 fun _ => 8) = f (regs.map e.reg)
```

For every state of the registers at entry and whatever the two calls
return, a run makes those two calls and no other call, load or store.
The first is given the arena the caller passed and the second the word
the first returned. Neither is handed an address in the function's
frame. The run returns, and the word it returns is `f` of the words in
the argument registers. `scratch_F` proves it with `run linked_F` for
`f`, and `refine_F` proves that `run linked_F` is the model's value, as
for any other entry. The entry names the theorem in
`regions.execution`, beside the two routines' addresses in
`regions.targets`, and `hale ingest-lean` takes it as a root of the
replay inventory.

`HaleTrace.bracket` is the check that discharges it and
`bracket_checked` is its soundness. The check accepts any code whose
tree has this shape. It takes the returned word as an expression over
the argument registers, and refuses a word that a load or a call
returned, an address, a register the function lost across a call, and
a choice made on an order of less than a whole word.

The tree may branch between the creation and the release. A branch
makes no event, so every path through it has to end in the release of
what the creation returned and a return, and the word returned is the
choice on the branch's test, each path's word under it. An equality of
fewer than eight bytes is read as the equality of the two operands
masked to those bytes (`Test.whole`). An order on less than a whole
word, and a path that returns without the release or releases another
word, are refused. The x86-64 compiler builds a chain of early returns
this way, where the ARM64 one selects.

`Scratch.balanced` connects a run to the subregion contract
`HaleWord.Regions`. `HaleTrace.regions` replays a run's region calls
on the contract: a creation has to be of a fresh child of the parent,
and a release of the newest child. Where the arena the caller passed
is the contract's parent and the child the creation returned is fresh,
the replay of a `Scratch` run ends with the regions as it found them.
The subregion the entry opened is released before it returns, and
nothing else was released. `scope_F` states the same balance on the
decoded expression.

On Wasm32 the hidden arena arrives in parameter zero and the words in
parameters one through the arity. The reader follows each call with
its own locals and operand stack, logging the two runtime calls and
their actual operands. A private helper can return a word. The region
handles cannot be used as words. The module supplies the function
indices by name and signature. The same `bracket_checked` proof and
`regions.execution` root apply to the arithmetic, repetition and
whole-word selection fragment. The word reader also supports masks.
Those keep the value and scope proofs without an extra event theorem
because the Wasm reader writes no mask as an event term. No execution cost
bound follows from the arithmetic result.

Proved, for one artifact: the obligation and the balance above.
Assumed: the reading of each instruction, where the arena and the
arguments arrive, the calling convention of the two routines, and the
subregion contract, which covers neither the allocator's internals nor
a failed creation. Not followed, and so left to the model theorem: an
entry that allocates in its subregion or makes any other call, a
second subregion inside the first, more arguments than arrive in
registers, and the other native targets. Such a claim was left to its model
theorem before as well. What is new is that an entry of this kind
whose instructions the readers do not know is refused with the rest of
the artifact proof, as any other linked entry is. A runtime that
linked without either routine cannot have such an entry.

The readers gained the forms these entries use: on x86-64 `LEA` with
an index register scaled by one to eight and no displacement or an
8-bit one, and `IMUL` of two registers. On ARM64, `ADD` and `SUB` of a
register shifted left by up to three bits, `LSL` by one to three, and
`MUL`. A term of the tree can be a wrapping product. The record
analysis of the next section still refuses a product stored to a state
word.

### Plain entries, tables in the image and callers

`rateCard` in `tests/lean/verification/rate_card.hl` returns one of
sixteen packed words by a band number: a base charge and, twenty bits
up, a mask. `cardBase` and `cardMask` take the two fields apart, and
`charge` adds to the base the bits of a second argument that the mask
lets through. Both compilers inline the card into each of the three,
keep the chain of sixteen equalities as bounds on the band and two
tables of seven words in the image's read-only data, and build
`charge` inside a scratch subregion. Four things were missing for
such code.

**A plain entry.** The word reader follows straight-line code and a
few selects. On Linux x86-64 and macOS ARM64 an entry that it does not
follow is given a second reading by the trace reader, which knows
branches and more instruction forms. Such an entry owes that it makes
no event:

```lean
def HaleTrace.Pure (sp : Nat) (regs : List Nat) (t : Tree) (f : List W → Option W) : Prop :=
  ∀ e : Env, (t.run sp e 0 fun _ => 8) = ([], .ret) ∧
    (t.value sp e 0 fun _ => 8) = f (regs.map e.reg)
```

Every run of the tree returns with no call, load or store, and the
word it returns is `f` of the argument registers, whatever the other
registers hold. `HaleTrace.plain` is the check: a tree of returns and
of branches on whole-word tests or on equalities of fewer bytes, with
the word returned as a choice on the tests. `plain_checked` is its
soundness. Every private entry on those two targets whose arguments
arrive in registers gets both readings, the word reader's first:

```lean
theorem pure_F : entry_F.isSome = true ∨
    HaleTrace.Pure sp regs tree_F (run (HaleTrace.plain regs tree_F))
```

and `linked_F` is the word reader's expression where there is one and
the tree's elsewhere. The manifest names the theorem as the entry's
`execution` and the argument registers as `registers`. An entry in a
scratch subregion keeps the obligation of the section above.

**A call of a function of the model.** The trace reader stopped at
every call but the two region routines. It now follows a direct call
to a free function of the model into the callee's code and back: on
x86-64 the return address is pushed and `RET` pops it, on ARM64 `BL`
leaves it in X30 and `RET` goes there. Such a call makes no event, so
the tree is of the caller and its callees together, read from one
window of the file that spans them (at most 4096 bytes), and the
obligation above is about all of that code. The generator finds the
callees from the entry's direct call targets, a few levels down, by
their symbols, and the manifest lists them as `follows`. A callee
that returns anywhere but to the address after its call is not read
as returning: the reading goes where the processor would, or stops. A
call to anything else stays an event, as it was.

**A table in the image.** A load from the image's read-only data is
not an event where the reader can say which word it is. The bytes are
given to the reader beside the code: for every address the code forms
(`ADRP` and what completes it, a RIP-relative `LEA`), up to 256 bytes
of the file from that address, from a segment that is mapped without
write permission. They are part of the artifact under proof exactly as
the instruction bytes are. The reader keeps the tests taken on the way
to each instruction with how they came out (`State.facts`). A load of
eight bytes at such an address plus eight times a word is read where
a test on the path bounds that word, or its sum with a constant, as
an unsigned word below at most 64: the value is the choice among the
table's words on the index (`State.entry`). An x86-64 compiler bounds
`c - 265` and then loads at `table - 8 * 265 + 8 * c`, which is the
same table from its start. The last word of the choice stands for an
index past the bound, which no run that reaches the load has. A load
the tables do not cover, or with no bound on the path, is an event as
before, so the entry is refused.

**The caller's arena.** An entry in a scratch subregion that calls a
function of the model hands the runtime its caller's arena first
(`lotus_set_caller_arena`), between the two region calls, and the
compiler leaves that call in place when it inlines the callee. Its
obligation is `HaleTrace.ScratchSet`: three calls and no other event,
the creation and the hand-over each on the arena the caller passed,
and the release of what the creation returned. `bracketSet` is the
check and `bracketSet_checked` its soundness. The manifest lists the
third routine in `regions.targets` and says what is assumed of it in
`regions.requires`: that it changes no region.

**By cases of one input.** `charge` reads six bits of the band and
eight of the reading under a mask that depends on the band, which is
more than the comparison of the section before last enumerates. With
the band given, both the linked expression and the body come down to
the same small text. `HaleIR.Finite.staged i x y` gives input `i`
each value of the bits the two read of it (at most twelve), evaluates
in both what then reads no input (`fix`, `fold`), and asks that what
is left be the same text up to the order of the operands of a sum, a
product, a bitwise operation or an equality (`same`). Nothing else is
enumerated.

```lean
theorem HaleWord.staged_agree {n : Nat} {code : Option Expr} {body : HaleIR.Expr n .word}
    (h : stagedAgree code body = true) (ρ : Inputs n) :
    run code (List.ofFn ρ) = some (HaleIR.eval ρ body)
```

`refine_F` tries it where the comparison on every value says nothing
because the two read too many bits, before the proof the entry had.

The model equation of a reference claim (`c_N_fM_model`) and of these
comparisons is now proved by unfolding a choice on a comparison to an
`if` on that comparison (`HaleIR.eval_choose_lt`, `_le`, `_eq`), which
is the text the source function has. The case split it used before
gave up on a body of some thirty nested choices.

The trace readers gained the forms this code uses. On x86-64: `SHL`
and `SHR` of a register by a literal; `AND` with a literal, `SHR` by
one, `INC` and `DEC` on the low byte of a register; `ADD`, `OR`, `SUB`
and `CMP` of a register with a 32-bit literal; `ADD` of a negative
8-bit literal; `SHLX`; and the conditional jumps with a 32-bit
displacement. On ARM64: `MOVK`; `AND`, `ORR` and `EOR` of a register
shifted by a constant; `UBFX`; `BFM`; `ADD` and `SUB` of a register
shifted left by more than three bits; the 32-bit `ADD` and `SUB` of a
literal; and `LSLV` and `LSRV`. A shift by a register is read where
the amount shows a mask on its low six bits, as the choice among the
shifts by the mask's submasks.

Both claims of `rate_card.hl` are bound on Linux x86-64 and macOS
ARM64, and `charge`, which encloses both call sites, is proved against
its body. A table word changed in the linked file is refused, and so
is the bound of a table load raised by one. The followed call is
checked on compiled code in `tests/lean/verification/near-calls.lean`
on every host; no fixture in the tree has a compiler keep such a call
yet. The same file has the x86-64 table load with a constant taken off
the index, from compiled code, with its bound raised by one as the
case that differs.

Proved, for one artifact: the obligations above, and that the entry
computes its body. Assumed: the reading of each instruction; that the
image's non-writable segments hold at run time the bytes the file has
for them; where the arguments arrive; and for the hand-over, the
convention and the contract named in `regions.requires`. Not covered:
a call through a register or to a routine of the runtime other than
the three named, a load of fewer than eight bytes from a table or
with an index the path does not bound, a table of more than 64 words,
a callee further than 4096 bytes from its caller, and what is left
of two expressions when it is not the same text.

### Array entries in caller memory

A free function that writes a caller's fixed array has an ordered
source routine, `source_F`, when `buffers[].execution` is proved or
`array_routines[]` has a `returns_F` for it. With
`--lean-artifact` on Linux x86-64 and macOS ARM64, `carries_F` holds
the linked entry to that routine. It says, for every memory, every
register at entry and every address of each array:

- the source has a result, so every subscript is inside its array;
- every run of the entry returns, and returns the source's word;
- every byte the entry loads or stores is in a declared array;
- the entry leaves the source's bytes in every declared array.

The arrays can overlap in any way, partly or as one array passed
twice. The check keeps the order of a load and a store, or of two
stores, unless their addresses are a constant distance of a word or
more apart in one array. Different array parameters are never assumed
apart. On a branch each path is compared with the paths of the source
that some input takes together with it, and a comparison the compiler
merged, such as one unsigned test for a lower and an upper bound, is
held to the source's own tests. A load narrower than a word, a 32-bit operation and a product of
sign- or zero-extended halves are compared with the source's word by
the bits the source keeps.

The entry's calls are to `lotus_arena_create_subregion`,
`lotus_arena_destroy` and `lotus_set_caller_arena`. Such a call can
return any word and can change any byte outside the declared arrays.
Any other call is refused. `artifact.buffers[]` gives each function's
`status`. A `linked` row names the theorem, the entry's address and
window, the argument registers, the runtime addresses and the premises
the theorem leaves to the caller and the runtime:

| premise | meaning |
|---|---|
| `live_layout` | each array's words are mapped for the whole call |
| `arrays_outside_entry_frame` | no array overlaps the entry's own stack frame |
| `runtime_calls_return` | the three runtime calls return |
| `runtime_calls_preserve_declared_arrays` | they change no byte of a declared array |

A 128-bit register is read as two words. The readers follow the moves
of 16 and 8 bytes between memory, vector registers and general
registers, the moves of a half within and between vector registers, the
bitwise operations, and addition and subtraction of the two halves
(SSE2 on x86-64, AdvSIMD on ARM64). A 16-byte load is two loads and a
16-byte store two stores, the lower address first, and both words are
loaded before either is stored. A vector register keeps nothing across
a call, and one that has not been written since is not read. An x86-64
form that faults on a misaligned address is followed only in the
entry's own frame, where the address is known. An ARM64 entry that
writes V8 to V15 is refused, since their low halves belong to the
caller. A 256-bit AVX register is read as four words, by the same moves
and operations and by those that broadcast a word, permute the four or
move one half in or out. An AVX instruction on 128 bits clears the upper
half, as `VZEROUPPER` does for every register, and an SSE instruction
leaves it. An aligned move of 32 bytes to or from memory is not
followed, since nothing is known of an address modulo 32. On 64-bit
lanes the readers also follow low-half and sign-extended 32-to-64-bit
products (`PMULUDQ`/`VPMULUDQ` and `PMULDQ`/`VPMULDQ` on x86-64),
immediate and per-lane logical and arithmetic shifts (`PSLLQ`, `PSRLQ`,
`VPSLLVQ` and `VPSRLVQ` on x86-64; `SHL`, `USHR`, `SSHR`, `USRA` and
`SSRA` on ARM64 `Vd.2D`), 64-bit lane comparisons and lane-mask selects
(`PCMPEQQ`, `PCMPGTQ`, `BLENDVPD` and `VBLENDVPD` on x86-64; `CMEQ`,
`CMGT`, `CMGE`, `CMHI`, `CMHS`, `BSL`, `BIT`, `BIF` and `MOVI Vd.2D` on
ARM64), verified immutable 8-byte `.rodata` constant loads (`rodata`),
and bounded intra-image private helper calls (`helpers`, up to depth 4).
Operations on narrower lanes, unverified image data, and EVEX
instructions are not followed.

A store that a later one overwrites, and a store of the word that is
there already, make no difference to the comparison, so the compiler may
leave them out. Words are compared as terms under the tests of the path.
Where the compiler simplified a word from the range those tests leave it,
as `x + 4` to `x | 4` for an `x` below 4, or used that a subscript can
only be one literal, the terms differ and Lean refuses the entry, and
with it the package.

A choice between two values may also be computed. On x86-64 the
readers follow SETcc into a register that was cleared before the
comparison, SBB of a register with itself after a subtraction, which is
all ones on a borrow and zero otherwise, and LEA with a scaled index and
no base. On ARM64 they follow CSINC, CSINV and CSNEG. Any other SBB is
not followed.

An `open` row gives the reason: an argument on the stack, a function
with no entry of its own in the file, an entry of 4096 bytes or more,
or an entry that uses vector registers in a way the reader does not
follow. Any other instruction the
reader does not follow makes Lean refuse the package. A package whose
only linked evidence is of this kind has the profile `hale-buffer-v1`.
If every such row is open, and there is nothing else to link, there is
no package and the first reason is reported.

`carries_F` is evidence about the function. It is not a linked binding
of a claim about its result, and such a claim stays in
`model_only_ordinals`. `hale ingest-lean` requires `execution_F` or
`returns_F` beside it, checks its statement against the row and counts
it under `instruction_semantics`. A function whose ordered routine is
open has no row. Hale does not check a fixed array's subscript at run time. For such a
function `bounds_F`, where the package has it, speaks of the source
alone, and nothing is shown of the entry.

### Linked quantized transfers, mapped weights, and pipelines

When `--lean-artifact` verifies `carries_F` for a written quantized
buffer stage and its instruction tree satisfies output-port write
confinement (`HaleTrace.Quantized.storesOnly`, ruling out even
value-preserving writes to read-only input or mapped-weight ports), the
package instantiates a target-neutral `HaleTrace.Quantized.LinkedRun`
(`linked_run_F`) and emits linked component theorems in `Artifact.lean`:

- `artifact.quantized_transfers[]` records `linked_transfer_buffer_F`
  (`linkedWordTransfer` or `linkedScatterTransfer`), carrying every
  written output component's signed error interval against the
  full-precision reference and the outer byte frame to actual linked
  execution, plus `linked_trajectory_F` for multi-call error
  accumulation when `trajectory_F` is present.
- `artifact.mapped_weights[]` records `linked_mapped_transfer_buffer_F`
  (`linkedMappedWordTransfer` or `linkedMappedScatterTransfer`) and,
  when dispatches are present, `linked_mapped_dispatch_O_E_F`
  (`linkedDispatchedMapped`). Read-only memory-mapped weight spans
  (such as `PROT_READ` / `mmap.ACCESS_READ` pages passed across C or
  Python `ctypes` bindings) require only `Fits` and disjointness from
  the writable output port (`output_port_unmapped`), never Hale arena
  ownership, and `storesOnly` guarantees the linked entry performs zero
  stores to mapped ports.
- `artifact.buffer_pipelines[]` records `linked_pipeline_P`
  (`linkedComposed`) when both stages are linked, and
  `linked_pipeline_accel_P` (`linkedAcceleratedStage1`) when Stage 2 is
  linked and Stage 1 is a status-checked `@ffi("c")` accelerator
  dispatch whose fallback stage is linked. Under Stage 1's external
  write-frame premise alone (`Device.Frame`), linked Stage-2 execution
  preserves unconditional output saturation ranges (`output_ranges`),
  read-only mapped weights, and the outer byte frame even on adversarial
  intermediate heap contents; nonzero device status executes the linked
  fallback entry and recovers the exact two-stage full-precision error
  intervals (`end_to_end`).

These linked component theorems do not claim linked coverage for
`model_only_ordinals`. `hale ingest-lean --artifact` resolves every
entry, private helper window, and `.rodata` word directly from the
supplied binary image, verifies definitional equality of each stage's
`LinkedRun` placement and `MeetsRW` execution premises in Lean, and
checks every linked quantized, mapped-weight, dispatch, and pipeline
root in the dependency graph.

### Wasm32 array entries

On Wasm32 the same ordered source routine and byte-memory comparison
apply. `WasmArray.lean` resolves the private entry from the entire
module. Local zero holds the caller arena. Remaining locals receive
i32 array addresses or i64 scalars in parameter order. The entry
returns one i64 word. Each arm of a branch carries its own stores and
load results, so a copy can read what it just wrote. A malformed input
return must preserve exactly the bytes that the source preserves.

The reader lifts wrapping i32 addition, subtraction, exclusive or and
left shifts up to a memory access with zero offset. Loads can read a
full word or zero-extend one, two or four bytes into an i64. Stores
write a full word. The reader also follows one level of direct calls
to defined helpers returning an i64. The typed operands initialize
fresh locals. Each helper shares the caller's memory and event numbers.
An imported function cannot serve as a helper.
`WasmArrayProof.lean` uses the shared proof that every touched byte
belongs to a declared array. Under
`declared_bytes_inside_initial_wasm_memory`, truncating those addresses
to 32 bits preserves each load and store and all the bytes fit.
The caller also supplies `live_layout`. The three named runtime calls
above must return and preserve declared arrays. The proof assumes no
separation between array parameters.

For a supported quantized transfer, `WasmLinked.lean` instantiates
`HaleTrace.Quantized.LinkedRun` from `carries_F`. The shared store
checker restricts writes to the output port. The Wasm proof transports
that restriction to the actual 32-bit addresses, including intermediate
stores in a helper. With a mapped weight span disjoint from the output,
no such store targets the weights. Quiet runtime calls still require
their frame contract.

`linked_run_F` uses `Placed` and `WasmFits` for the invocation and
`MeetsRW` for execution on the truncated tree. Ingestion checks both
definitions against the original bytes. Linked transfers read the
reported signed component bounds from the resulting heap. A pipeline
requires both linked stages and the declared placement and frame
premises. Accelerator success still requires a device discrepancy
contract for an end-to-end error bound. The physical mapping, device
implementation and host behavior remain external.

A linked row records the Wasm ABI, argument locals, runtime roles and
premises. Ingestion checks `carries_F` against the symbol bytes and
`shape_F` in the same module. A separate function proof leaves the
claim's own ordinal unchanged. Missing entries, unsupported calls
and SIMD outside the reader can leave individual rows open. Other
uninterpreted reachable operations fail the proof.

### Linked Wasm service histories

A method projection retains its displayed `method` and the resolved
`canonical_method`. The Wasm symbol uses the canonical owner and
method, even when the source refers to an imported locus through
an alias. The importer checks the reader on those symbol bytes.

The importer checks each history name against the projected method
and its symbol, then checks the ordered offsets and method reader
against the imported definitions. The history must use that receiver's
tree, layout and answer proof. Record histories must also retain the
allocated receipts. A scalar history with identical state offsets
cannot supply that guarantee.

For a supported service with one word in the request and one in the
receipt, the state words live on the receiver itself or on a child
reached through a single link. The Wasm reader starts at the named linked method.
It follows the operand stack, locals, integer arithmetic, loads, stores,
direct runtime calls and both successors of conditional control flow.
For records the return theorem requires a pointer on every path. A separate proof
uses the actual returned address to read the receipt after the last
store, including the path that copies it into the caller's arena.

For each supported model step, `handles_F` also proves the shared
`HaleTrace.Answers` relation on this same instruction tree.
`HaleTrace.respond` uses four-byte pointers, receiver local 0 and
either the word in local 1 or the word at offset zero from that pointer.
The proof compares the state in source field order and the actual reply
to the two projections of one `method_F` application. It requires
separate receiver cells (`Sep`), disjoint request memory (`Apart`)
and runtime effects and fresh allocations satisfying `Lives`.
The reader follows the same annotated and inferred call chains as the
source proof. Where the model proves idempotence, `repeats_F` uses
that law for successive executions with the same receiver and input. It proves
equality of final state words. The replies can differ.

Package replay selects these roots through `method_step` and
`repetition`. Ingestion checks their proof dependencies, method identity,
request and reply shapes, field order and physical cells against the
service entry and source projection. A method outside the supported
calling conventions, including a fallible method returning through an
extra pointer, remains open. A failed state or reply equation fails
the linked check. The method proofs alone establish no claim about
caller reachability, repository effects or queue delivery.

For a record method, the conditional `dispatch` theorem also uses
the exported entry's actual forwarding wrapper. It scans instruction
boundaries in the forwarded command and interprets straight-line
intervals between direct calls to the same linked method. The first
arguments come from a pure prefix of at most 32 instructions. The
reader follows at most 256 instructions through the second call and
scans at most 4095 instructions in the caller. No branch, mutable global,
indirect call or other service may intervene. The manifest names the
interval computation. A missing or empty result provides no dispatch
evidence and leaves the separate method theorems available.

The optional entry replay starts from a fresh exported call with
arguments (0, 0). It follows up to 4095 command instructions, including
the branches before the selected pair. It uses the same command frames,
shadow stack, world and live allocation checks as the command proofs.
It stops only on the active path at the selected interval's start with an
empty operand stack. The local values at that point supply the argument
expressions. The request must be initialized and come from a local.
At the join, initialized pointer, word and byte loads from the
allocation and stack logs must agree with the supplied byte memory.
Both calls must honor the resulting caller-arena override. The proof
derives agreement of intervening setter operands with this override
from the interpreted events and the values of the entry locals.
The joined caller arena must be live. Below the active stack, replay
records only distinct aligned registrations of the initial root handle,
queue or frame pointer. The host must identify these slots as reserved
and disjoint from runtime-private state.

This prefix assumes enough memory growth for a monotone, 16-byte aligned
schedule above the initial stack, including fresh opaque handle values
and the effective fallback arena. The installed queue must stay idle.
Initialization and unwind registration must succeed without invoking
teardown, revealing events or modifying application bytes. Runtime-private
storage, including TLS, must be disjoint from application accesses.
An unsupported prefix or a skipped pair provides no entry evidence.
The general interval theorem remains
available under an explicit reachability assumption with supplied locals.

The manifest's entry computation selects the first decoded interval.
Replaying to a later interval executes earlier calls to the same linked
method against the evolving allocation log. It records their arguments,
return addresses and receipt words, including discarded results. This
requires initialized reads, truthful arena membership, balanced releases
and a restored caller arena. A linked assertion must take the success
path and record exactly one pass at its position among the calls. The test
state must start clear and the host must honor the pass and status calls.
The prefix alone gives no retry or transport evidence for earlier calls.

Both calls must return on the same live receiver. A caller-arena setter
may update only the runtime override, with the same live handle, and
must be silent for this observer. A separate byte replay checks loads
and stores between the calls. The private-step proof requires each
write to miss the protected headers, link, fields and retained receipts.
The two invocation equations use the actual request words at the two
boundaries. Reuse of a request local is derived from interpreted
operands. It proves equal requests when intervening stores also miss
that word. Equal requests yield one ordered retry history including
both receipts. Each visible row also records the projected state at
the return of that call, even on loss. Dropping a result does
not establish transport loss. These intervals leave source-site
matching and command completion open.

Where the inferred parent frame has a checked retry projection,
`service_F_session` applies `Partition.bind` to the linked method's
simulation. A single live receiver has one routing key. Every attempt
carries its own input and the actual receipt observation, including
when the transport loses the acknowledgement. A returned record
contributes its word at the result pointer. A scalar seam contributes
its returned word. Injectivity is proved for each reply encoding.
A private step has to preserve the observed state and emit nothing.
Bounds require a reachable initial state. Classification of a retry
requires the same input throughout that history. This gives no routing
guarantee for different receivers and assumes no durable store.

When the frame names a store operation, `service_F_commit` uses the
same invocation for the projected update and the word returned by the
linked method. The additional `service_F_routed` theorem takes a
provider attempt starting at that projection with the same request.
It applies the source's `frame_session_F`, which requires `Implements`
and `ReportsWith` for the resolved operation and `Routes` for the
queue. A completed attempt gives the linked post-state at the routed
key, the returned word or a loss notice, and the provider's ordered
completion events. An attempt stopped before entry leaves that key
unchanged and carries a refusal or loss and its own event sequence.
Every other key keeps its projected state in both cases. A lost
notice alone cannot distinguish these outcomes. These assumptions
neither supply a physical provider nor cover restarts.

With a derived caller proof, `caller_segments` names separate Wasm
theorems for the hook's checked pairs. The caller must reach the pair on
the specified child of the live owner. Given the hook mapping and
preservation of direct call order, a check compares the count and
ordinal among **all** direct uses of this target, including uses outside
the supported intervals. It requires the two instruction addresses, a
reused request local and the source's private update. The `registered` reader
finds the unique stack address registered at startup and the unique
i32 local holding the outer frame base. It adds their displacement to
the source layout, checks the live owner header and requires the child
pointer to be the start of a block allocated in that arena. The child
has its own live header. This assumes faithful startup registration.
The reader also reloads the root, queue and owner pointers from their
registered slots. A missing or ambiguous registration leaves the
conditional interval proof with a supplied owner local available.

For each selected pair the execution theorem connects the two
actual requests and receipts, ordered events, source reply bindings
and optional private increment to the checked source trace. It requires
an execution satisfying the interval's memory and runtime contracts.
A lost acknowledgement requires a separate transport observation.
The importer matches the hook, target, ordinal and both call sites to
the source row. It checks that row against the imported trace and
segment, including the request, reply bindings and private increment.
It checks the caller link, private field and offset against the imported
cursor for every frame local. These extra roots add no claim credit.
An unavailable interval leaves the method proofs intact.

A service execution needs its own frame transfer and the corresponding
session theorem, even if a sibling already uses that theorem as a root.

The optional `outcome` continues through both calls and the gap. It
checks the request and owner link at entry, executes the linked method
for each call, and reads both replies from the returned addresses.
Each initialized read used at the join must agree with the individual
bytes of the allocation log or stack. This supplies a concrete initial
byte memory. The theorem also applies to every memory agreeing on these
reads. It replays the stores on a single memory, checks the repository
fields in declaration order at entry and after each call, and checks
that the first reply remains readable after the second call. Each
earlier receipt must still be readable at its own address at the join
and at exit. The two new receipts extend that list in return order
even if the transport loses a reply. A private increment requires
the initial and final journal words. Replay checks
the intermediate and final fields against the interpreter's heaps.

The kernel checks whether the linked reader returned an outcome.
The generated `verified` theorem is a separate replay root. On success
it supplies the decoded intervals, the concrete outcome and the
execution proof. Otherwise it establishes that the outcome is absent.
Independent method evidence is available in either case.
The importer also checks that selection, arrival and registration
names refer to this segment.

For the same receiver, every earlier call in the prefix now contributes
its actual request, reply and repository post-state to one ordered
`Partition.stamp` history through both attempts. The checker compares
the child pointer and projected words at each join. Intervening caller
writes must miss the headers, link, observed words and retained receipts.
The history takes a notice for each earlier return and both attempts.
A later request may change the state again. Only the selected repeated
pair receives the source retry classification. The history covers the
method observations under a silent host for the intervening operations.
It does not establish execution of the rest of the enclosing command.

With a composed retry view, the same steps give the nested repository
update and actual reply at each call. An external store still needs `Implements`
and `ReportsWith` for the named operation and a routed schedule needs
`Routes`. The direct-call replay assumes a quiescent installed queue,
serialized execution, fresh aligned allocations and live arenas.
The named runtime calls preserve application bytes and emit no events
under the chosen observer. Runtime metadata is separate. Unavailable
outcomes leave the interval and independent method proofs intact.

For a caller segment with that provider contract, `store.routed`
specializes the verified outcome to two attempts for the selected key
and request. At entry the provider projection must equal the linked
receiver state. Between attempts, a history with no visible rows must
preserve every key and have an empty event list. These properties
follow from the routed session. Both attempts preserve every other
key. A first completion uses the first linked receipt and makes the
second linked receipt available on a completed retry. A first stop
leaves the state unchanged, so a completed retry uses the first
receipt instead. A lost notice admits both cases. Each attempt keeps
the corresponding ordered completion or stop events. This comparison
does not turn a dropped local return into a transport observation.

The resulting `Lifecycle.run` equation uses the actual child state and
receipt bytes, both ordered observations, the source's saved replies
and the projected private word at entry and exit. It describes the
source bindings. Later use of saved values by the command is outside
this interval. A separate loss history requires a transport observation.
No match gives no caller result. Method proofs remain separate.
The later retry in `settings.hl` observes receipts 18 and 27 and
advances the private journal word from 0 to 1. Whole-command
completion and restart behavior remain open.

The scalar profile reads an i32 receiver followed by an i64 request
and checks the i64 return on every path. The request can be zero or
any other word. No allocation is needed for either argument or reply.
`Scalar.Ready` replays loads and stores against a single memory and
frames both headers, the child link and observed fields at runtime calls.
The proof checks the parent passed to creation, the handles released
and the restored caller. Every store must hit a declared field. The
ordered history uses the returned word even on a completed loss.
Caller-owned words held before the history remain readable.

A direct method has a null child offset in the inventory. Its first
four bytes hold the arena header. Offsets are measured from the actual
receiver, with no implicit pointer read. A method which never changes
the caller need not query it. When an adapter calls a scalar write
method, the independent write entry has its own checked history and,
where proved, repetition theorem. These checks stand separately from
the enclosing adapter proof, including after inlining.

For a scalar reference the binding projects both the invocation and
the group theorem. It evaluates the reference with the original field
words in declaration order followed by the request. The index of a
member in that theorem comes from the sorted group, independently of
the position of its invocation in the evidence. A missing member
leaves the claim at model level. This entry proof does not cover the
caller's surrounding code.

Each record invocation assumes a validated module and defined accesses to
live, disjoint storage as specified by `HaleWasm.Trace.Live`. The
request, headers, child link and state words are protected across
runtime calls. Allocations are fresh and successful, caller queries
return the effective handle, and a successful subregion creation
returns a nonzero handle. Clearing the override or releasing the active
handle permits the next query to return the fallback. The routing proof checks the actual operands
for creation, restoration, release and receipt allocation. The proof
does not establish allocator correctness or availability.

One linked history threads a single memory and a list of retained
receipts through finite serialized attempts at the same receiver.
The same request word may arrive at different addresses. Completion
records the actual post-state and receipt even if the acknowledgement
is lost. A refusal or loss before entry leaves memory unchanged.
`Captured` relates the final list of readable words to those attempts
in newest-first order. The caller must retain the allocations, runtime
calls must frame them, and method stores must stay away from them.

The observer selects ordered events from the two states, request and
receipt, or a separate sequence for a stopped attempt. Runtime calls
must contribute no additional visible events. A private step has no
notice. Its byte replay rules out calls and checks that every store
misses the observed locations, headers, link and retained receipts.
Consequently the state projection and event sequence justify each
stutter. The claim neither hides transport loss nor infers exactly-once
delivery. The single-call and history results remain available without
an idempotency theorem. Where repetition is proved, the same history
also satisfies `HaleCore.Retry.PrivateService`.

### Record state behind the receiver's pointers

A locus with a signed slot in a value record keeps each record behind
a pointer in its receiver, and the receiver decoder above reads only
the receiver's own words. On Linux x86-64, macOS ARM64 and Wasm32 the methods
of such a locus are read by the instruction readers of the session
proof below, and their entries have `"abi": "hale-record-receiver"`.
Its other signed slots can be the receiver's own words. A
`linearizable` law over such a locus remains outside this proof.

`cells` in the entry gives the word of each slot in field order. A
slot of the receiver itself is one offset. A slot in a record is the
offset of the receiver's pointer to the record and the offset of the
word in the record. The receiver's words follow its header word in its
physical order, a pointer for each record among them, and a record has
one word for each field in declaration order. A method that keeps its records anywhere else fails
the check. Nothing else ties these offsets to the source names, so
they are trusted in the way the receiver offsets are.

`HaleTrace.update` follows a method's tree and gives the value the
method leaves in each record word in scope, over the words at entry
and the method's arguments:

* An eight-byte load of a state word of the receiver itself is that
  word's current value, which is the stored value after a store.
* A load of the whole of one of the receiver's record pointers is that
  record's address, and an eight-byte load through it is the word's
  current value in the same way. A pointer is eight bytes on the two native
  targets and four bytes on Wasm32.
* Any other load is not followed. A test or a store that uses its
  value is refused.
* A store has to be a whole word, of a followed value, to a state
  word in scope. A store to any other word of the receiver, a pointer
  to a record among them, through an argument, or to a word outside
  the scope is refused.
* A test that compares two followed values as whole words, for
  equality or signed order, joins its two sides word by word. Any
  other test, of a word the analysis does not follow or of less than a
  whole word, is accepted only where its two sides leave every state
  word with the same value, so that what it compared does not matter.
* A call has to be to `lotus_arena_create_subregion`,
  `lotus_caller_arena_or_global`, `lotus_arena_destroy` or
  `lotus_set_caller_arena`.
* A path that halts, or that meets an instruction outside the readers'
  set, is refused.

A value is a record word at entry, an argument, a literal, a sum or a
difference of two values, a value plus a literal, or a choice between
two values by a whole-word comparison. Sums and differences wrap, as
the projected transition's do. The Wasm reader also interprets a
left shift by one as a wrapping sum. The record analysis does not
admit general multiplication or division.

For these methods the readers also read the signed orders on a
whole-word compare, a compare of two registers, a store of a register
through a pointer, the zero register as the source of a store and the
pre- and post-indexed pair on the stack pointer on ARM64, and a jump
out of the function as a tail call. A tail call needs the frame gone
and the callee-saved registers as at entry. They read the addition and
subtraction of two whole registers and of a small literal, and a
conditional move or select on equality or a signed order. On ARM64
the second register of a sum or difference may be shifted left by one,
which is that register added to itself. On x86-64 an
addition, a subtraction, an increment or a decrement can be of a word
in memory: that is a load and a store of the same word, in that order.
A compare there can be of a word in memory with a register, which is a
load.

`update_runs` carries the analysis to every run. Memory is a byte at
each address. A run supplies the registers at entry, the word each
load returns and the result of each call, and its events are replayed
on a memory: a load returns what the memory holds, a store changes it,
and a call may change anything that its contract does not hold fixed.
Every run of an accepted method, replayed on the memory it started
with, returns and leaves each record word in scope with the value the
analysis gives. It has two premises, which are assumed and not proved:

* Separation. The record words in scope and the receiver's pointers
  to them share no byte. Ownership of a value record is meant to
  supply this, and the projection's refusal of a possibly borrowed
  record is its counterpart in the source. No theorem connects the
  two.
* The routines a method calls leave those words unchanged.

The obligation is separate from the way it is met.
`transition_lL_mM` is the projected transition as a function of the
state words at entry followed by the arguments. It comes from the
source alone and is the same for every artifact built from it.
`HaleTrace.Realizes` is what a linked method owes it: on every run
replayed on the memory it started with, under the two premises, the
method returns and leaves the state words as the transition gives
them. The statement names no instruction, no analysis and no target. A
method that branches and one that selects, one that adds in place and
one that loads, adds and stores, and a build for another processor
each meet the same statement or are refused. `update` and `program`
are one way to meet it.

The representation is part of the statement: the width of a pointer,
`cells`, and `registers`, where the arguments arrive. Today the
compiler supplies all three from its own layout and calling
convention, and they are trusted. An artifact that keeps its records
elsewhere would need its own, and nothing reads one from an artifact
yet.

The width of a pointer is the first argument of `Realizes`, and of
`update`, `program`, `Sep` and `Keeps`: `.eight`, or `.four` for a
target whose addresses are 32 bits. A state word is eight bytes at
either width. A record's address is the pointer's bytes read as an
unsigned number, a load is a pointer load only when it reads exactly
those bytes, and separation is stated over them: a state word may
begin where a four-byte pointer ends. The entry gives the width as
`pointer_bytes`. Both native targets use `.eight`. Wasm32 uses `.four`.

`WasmRecord.lean` resolves the body and its arena callees in the
linked module. The receiver is the first i32 local and the arguments
are the following i64 locals. The manifest records these local indices
in `registers`. The reader checks the function types, interprets local
and stack operations, follows both successors of conditional branches
and reads memory through the shared event tree. This profile admits
up to 32 signed arguments, 128 locals including parameters and 512
instructions on an acyclic path. It refuses global access, including
any use of the shadow stack. The module must validate, its accesses
must be defined in one Wasm32 memory, and the arena routines must
return normally.

The package then proves, for each method:

* `update_lL_mM`: the linked method's program, by position, is the
  projected transition for every state and every argument.
* `commit_lL_mM`: `Realizes` for the linked method and
  `transition_lL_mM`, from `update_runs`.
* `owned_lL_mM` derives that same transition from a live allocation
  layout and a bound on the bytes a call can change.

`HaleCore.Ownership.WordAt` locates all eight bytes in one allocation
and numbers them by their index within it. An address has at most one
allocation and byte index at a time. The allocation identity includes
the arena generation. The native layout labels the receiver allocation zero
and each record by its pointer slot plus one. It ties each offset to a
whole word. Two distinct slots cannot overlap, even across modular
address wrap. This yields both fields of `HaleTrace.Sep`.

On Wasm32 two pointers may share an eight-byte slot.
`HaleWasm.Trace.Mapped` uses the four actual bytes at the pointer's
offset and names the record by that byte offset plus one. It uses
`WordAt` for the eight-byte state words. `clear` checks that logical
word slots are distinct and direct words avoid every pointer range.
The uniqueness of the allocation and byte index at an address then
implies `Sep .four`. `CallsOutside` bounds runtime writes to other
allocations. The proof uses this bound on the four pointer bytes
and all eight bytes of every state word to derive `Keeps .four`.

On native targets `HaleTrace.Frame` bounds each call's changed bytes by allocations
outside the protected set. `Layout.keeps` derives the two equalities
of `Keeps` from this bound and the same layout. A different instance
confined to bytes it has permission to reach also satisfies `Keeps`
for private records with no outstanding loan (`Layout.foreign`).
A live handle alone allows loans. Applying either theorem requires
evidence about the real allocator, the lifetime of the mapped storage
and the callees' footprint. A layout witness alone does not bound
writes by foreign code. The manifest names the conditional theorem in
`ownership` and its premises in `ownership_requires`.

A method that can fail is outside the obligation, which requires the
run to return. The analysis refuses a path that halts.

`c_N_lL_bytes` is the claim over the linked programs, in the form it
has for a receiver's own words. What stays trusted is the readers'
translation of each instruction and the offsets in `cells`. The
native readers keep a method's stack words to themselves: a store through a
record's address is taken not to write them, and a store to the stack
is no event of the run, so the stack is taken to share no byte with
the records or the receiver. Construction is outside these theorems,
since the initial vectors are the model's, and so are the callers,
concurrent observers and an interruption in the middle of a method.

### A child locus's state

A locus can hold another locus as a parameter. The child's signed
words are state of the parent too, named through the parameter
(`probe.peak`), and the projection lifts each of the child's methods
into the parent's state. The linked check follows both on Linux
x86-64, macOS ARM64 and Wasm32. A parent with no method of its own
still has the child's transitions to check.

`cells` gives a child's word as the offset of the parent's pointer to
the child and the offset of the word in the child. The second is read
from the child's own layout: a child locus begins with its own header
word, so its first signed word is not at its start, as a record's is.
The compiler keeps the methods of a locus with a child, and the
child's, in the linked file for the check to read.

Before lifting a child's updates the record reader checks the child's
own state machine. It refuses a composed machine with no child of its
own. Such a machine can include a service method whose failure or reply
uses a hidden result pointer. The record proof only accounts for the
receiver and ordinary arguments. Projecting its fields into the parent
does not establish that calling convention.

The parent's own methods owe `Realizes`, as before. Where the compiler
inlined a child's method into a parent's, the parent's tree stores to
the child's word through the pointer and the analysis follows that. A
parent's method that calls a child's method as a routine of its own is
refused: the call is not to an arena routine, and nothing yet carries
a callee's proved effect into its caller.

A child can be called on its own, so a claim over the parent has to
hold across the child's methods as well. Each is an entry of the
parent with an `under` object, which names the child's locus, the
parent's pointer to it, the child's own cells and the parent's
position of each. The child's method is read with the child as its
receiver, over its own words. `HaleTrace.under d at code` puts its
program in the parent's positions: the child's word `i` is the
parent's word `at[i]`, and the parent's other words stay. What it owes
is

```lean
def HaleTrace.RealizesUnder (p : Pointer) (field : Int) (S : List Cell) (self sp : Nat)
    (regs : List Nat) (t : Tree) (F : List W → List W) : Prop :=
  ∀ (e : Env) (P : W) (m0 m' : Mem), e.reg self = m0.pointer p (P + BitVec.ofInt 64 field) →
    Sep p P m0 S → Replay (Keeps p P m0 S) m0 (t.run sp e 0 fun _ => 8).1 m' →
    (t.run sp e 0 fun _ => 8).2 = .ret ∧
    state p P m0 m' S = F (state p P m0 m0 S ++ regs.map e.reg)
```

For a parent at `P` whose pointer at `field` is the child the method
is run on: under the parent's separation, and with calls that keep the
parent's state, every run returns and leaves the parent's state words
as `F` gives them, where `F` is the lifted transition from the source.
`commit_lL_mM` proves it from `realizes_under_of_program`, which rests
on two facts about a method the analysis accepts. `under_runs`: it
leaves the child's words as the analysis says. `update_frame`: it
stores to nothing but its own state words, so a word that shares no
byte with them, and that its calls keep, is as it was. That second
fact is what leaves the rest of the parent's state alone. The package
decides the side conditions on the two scopes: the child's cells are
words of its own, each is the parent's cell at the stated position,
and the parent names each word once.

`c_N_lL_bytes` then runs over the parent's updates and the lifted
ones. On Wasm32, the receiver in local zero must equal the four-byte
pointer loaded from the parent. `HaleWasm.Trace.OwnedUnder` derives
separation and call preservation from the live allocation map and
the restriction that runtime calls write outside these allocations.
The child uses its own field layout, including its arena header.

Assumed, beyond the two premises of the record proof, which are now
about the parent's state: that the child a method runs on is the one
this parent points to. A child reached from two parents, and a method
run on another instance of the child's locus, are outside the
statement. Not covered: a child that keeps records or children of its
own, a `linearizable` law, a parent's call to a child's method that
was not inlined, and callers of either.

### A method's model step on its linked body

The model gives each `@idempotent` method one step, `method_N`: the
state after it and its reply, from the state before it and the request
(see [Immediate repetition of a repository method](#immediate-repetition-of-a-repository-method)).
It composes a step for a caller that adapts a request, makes one call
to such a method and adapts the reply: a seam into a child's method,
or an API handler over that seam. On Linux x86-64 and macOS ARM64 the
linked check holds each of these methods' instructions to its step,
whether or not a claim names its locus. The compiler keeps such a
method in the linked file for the check to read.

A method needs no annotation for this. Where a claim about one
invocation selects a caller over a method, the model finds the step of
the method the chain ends in and composes the callers' steps from it
(see [Repetition through a method or callable seam](#repetition-through-a-method-or-callable-seam)), and those methods
are held to their steps as annotated ones are.
`tests/lean/regressions/wasm-dial.hl` is such a service. A method that
claims name directly, with no annotation and no caller above it, is
held to its step as well, in the `Functional.method_N` form described
below: `Ledger::apply` in `tests/lean/verification/methods.hl` is one.

A native build inlines a private method into its callers and drops its
body, and the linked check reads a method by its own body. So on native
targets the compiler also keeps each method that a claim about one
invocation selects, and each method its step calls through to. In
`tests/lean/regressions/wasm-knob.hl` nothing is annotated and no claim
names a locus, and its three methods are in the linked file for that
reason alone.

The method is read as a tree of events, as a record method is, and
`HaleTrace.respond` gives what every run of it leaves in its state
words and what it returns. Three things a handler does are followed
beyond what a record method does.

- It reads a request record. A record argument arrives as a pointer,
  and its fields are *given words*: the register the pointer arrives
  in, and an offset. A whole-word load of a given word is that word as
  it was at entry. The method stores to none of them.
- It makes a reply record. A call to an allocating arena routine
  returns a fresh object, whose size is the call's second argument. A
  store through that pointer is recorded, and returning the pointer
  replies the record's words. Every word of the record has to have
  been stored.
- Its state can be its child's. A caller's state words are its
  callee's: behind the caller's pointer to the child where the call
  goes through one, with the fields the caller keeps beside them.

What the method owes is

```lean
def HaleTrace.Answers (p : Pointer) (self sp : Nat) (allocs : List Int) (scope : List Cell)
    (regs : List Nat) (givens : List (Nat × Int)) (t : Tree) (F : List W → List W)
    (G : List W → Reply W) : Prop :=
  ∀ (e : Env) (m0 m' : Mem), Sep p (e.reg self) m0 scope →
    Apart p (e.reg self) m0 scope e givens →
    Lives p (e.reg self) m0 scope allocs (fun b => ∃ g ∈ givens, b = givenAt e g) m0
      (t.run sp e 0 fun _ => 8).1 m' →
    state p (e.reg self) m0 m' scope =
      F (state p (e.reg self) m0 m0 scope ++ inputs e m0 regs givens) ∧
    (∀ c ∈ scope, ∀ fl, c.through = some fl →
      m'.pointer p (e.reg self + BitVec.ofInt 64 fl) =
        m0.pointer p (e.reg self + BitVec.ofInt 64 fl)) ∧
    (G (state p (e.reg self) m0 m0 scope ++ inputs e m0 regs givens)).delivered m'
      (t.value sp e 0 fun _ => 8)
```

On every run replayed on the memory it started with, the method leaves
the state words as `F` gives them, leaves the receiver's pointers to
them as they were, and delivers the reply `G` gives. `F` and `G` are
over the state words at entry followed by the method's inputs: the
words its argument registers hold, then the given words. A `Reply` is
a word, the words of a fresh record, or `other`, which says only that
the run returned. A record is delivered where the run returns an
address and the words at that address are the record's.

`handles_N` is `Answers` with `F` and `G` taken from `method_N` itself:
`hstate_N` is the state half of `method_N` on the listed words, and
`hreply_N` its reply. A method that returns nothing owes its state
alone. The statement names no instruction, and the model's definition
is the one the model's own theorems are about. For a composed caller
`method_N` is the composition the model wrote, so its `handles_N` is
about the whole handler: the request adapted, the callee's step, the
reply adapted.

The model composes a caller's `method_N` only where its callee's step
repeats, and it proves that a claim's invocation is `method_N` only
for a method whose step it proved to repeat. It has a selected
method's step in another form either way: `Functional.method_N`, over
the same state words in one row, which is the form its claims are
stated over. On a native target a caller with no `method_N`, and a
method a claim selects whose step is not proved to repeat, are held
to `Functional.method_N` instead. The entry names that definition
under `model`, its `handles_N` is the same obligation, and it has no
`repeats_N`, since nothing says the step repeats.

Where the model proved the step idempotent, the linked method inherits
the law:

```lean
def HaleTrace.Repeats (p : Pointer) (self sp : Nat) (allocs : List Int) (scope : List Cell)
    (regs : List Nat) (givens : List (Nat × Int)) (t : Tree) : Prop :=
  ∀ (e e' : Env) (m0 m1 m2 : Mem), e'.reg self = e.reg self →
    inputs e' m1 regs givens = inputs e m0 regs givens → Sep p (e.reg self) m0 scope →
    Apart p (e.reg self) m0 scope e givens → Apart p (e.reg self) m1 scope e' givens →
    Lives p (e.reg self) m0 scope allocs (fun b => ∃ g ∈ givens, b = givenAt e g) m0
      (t.run sp e 0 fun _ => 8).1 m1 →
    Lives p (e.reg self) m1 scope allocs (fun b => ∃ g ∈ givens, b = givenAt e' g) m1
      (t.run sp e' 0 fun _ => 8).1 m2 →
    state p (e.reg self) m1 m2 scope = state p (e.reg self) m1 m1 scope
```

Two runs in a row on the same receiver with the same inputs, the
second starting on the memory the first left: the second leaves every
state word as the first left it. The two runs may differ in everything
else, where the request record is among them. `repeats_N` is
`HaleTrace.Answers.repeats` applied to `handles_N` and to
`idempotent_N`, the model's theorem. Nothing about idempotence is
proved a second time on the instructions: the linked method owes the
step, the step repeats, and the first run left the pointers to the
state where the second run finds them.

`artifact.methods` has a row for every method with a model step. A row
with `"status": "linked"` names `handles_N`, and `repeats_N` under
`repetition` where there is one. A row with `"status": "open"` gives a
reason: the method keeps its model evidence, the linked check says
nothing of it, and nothing is refused on its account. Read today: a
method with no rejection whose reply is nothing or one integer, on a
receiver whose signed fields are its own words, and a caller the model
composes a step for over such a method, and a method that can fail and
replies nothing or one integer. Open: a method of its own that replies
a record, a
record inside a request record, a child of a child, and a seam the
compiler folded into its caller, which has no body of its own to
read. A method that can fail has no `repeats_N` yet.

A method that can fail does not return its result. It returns whether
it failed, and writes its reply and the error's number through
pointers the caller hands it after its arguments: the reply's slot,
unless it replies nothing, then the error's, which is four bytes. The
analysis records a store of a slot's width at exactly the slot's
address, and what such a method owes is `Answers` with the slots:

```lean
def HaleTrace.Sends (p : Pointer) (self sp : Nat) (allocs : List Int) (scope : List Cell)
    (regs : List Nat) (givens : List (Nat × Int)) (outs : List (Nat × Pointer)) (t : Tree)
    (F : List W → List W) (G : List W → Reply W) (H : List W → List W) : Prop :=
  ∀ (e : Env) (m0 m' : Mem), Sep p (e.reg self) m0 scope →
    Apart p (e.reg self) m0 scope e givens → Clear p (e.reg self) m0 scope e givens outs →
    Lives p (e.reg self) m0 scope allocs (slotsOf e outs)
      (fun b => ∃ g ∈ givens, b = givenAt e g) m0 (t.run sp e 0 fun _ => 8).1 m' →
    state p (e.reg self) m0 m' scope =
      F (state p (e.reg self) m0 m0 scope ++ inputs e m0 regs (withSlots givens outs)) ∧
    (∀ c ∈ scope, ∀ fl, c.through = some fl →
      m'.pointer p (e.reg self + BitVec.ofInt 64 fl) =
        m0.pointer p (e.reg self + BitVec.ofInt 64 fl)) ∧
    (G (state p (e.reg self) m0 m0 scope ++ inputs e m0 regs (withSlots givens outs))).delivered
      m' (t.value sp e 0 fun _ => 8) ∧
    ∀ (i : Nat) (o : Nat × Pointer), outs[i]? = some o →
      m'.pointer o.2 (e.reg o.1) =
        (H (state p (e.reg self) m0 m0 scope ++
          inputs e m0 regs (withSlots givens outs))).getD i 0 &&& mask o.2.bytes
```

Each slot holds at return the low bytes of the word `H` gives for it.
A slot's word at entry is one of the inputs, after the given words,
because a slot the method leaves alone holds what it held. The model's
step of such a method is `HaleRetry.guarded reject_N commit_N`: a
rejection leaves the state and names its error, and otherwise the
update runs. `handles_N` is `Sends` with `F` the state of that step,
`G` the word 1 where the step is an error and 0 where it is not, and
`H` the reply in the reply's slot where the step succeeds, the error's
number in the error's slot where it fails, and each slot's word at
entry where the method has nothing to put there. The error's number is
the position of its variant in the enum, which the entry lists under
`errors`. That is how an error is handed over where no constructor of
its type carries a payload. With a payload anywhere in the type the
compiler hands every error over as an object it allocates, the
constructors without a payload included, so a method that fails with
such a type is open on every target. The source's declaration decides
this, not the linked file. `Clear` is what the caller owes for the slots: each shares
no byte with a state word, with one of the receiver's pointers, with a
given word or with another slot.

On macOS ARM64 the flag is the word the method returns. On Linux
x86-64 it comes back in a byte register: the method puts a literal or
a `SETcc` in the low byte of a register whose other bytes are what the
caller or an argument left there, and moves that register's low half
to EAX. Its caller reads the byte. Such a method is read by
`followSysVBytes`, which reads `SETcc` on a register that holds another
word than zero as that word with its low byte replaced, and it is held
to the low byte of what it returns: `handles_N` is `Sends` of
`hread_N.low8`, the tree of the linked method with every returned word
cut to its low byte.

```lean
theorem Tree.low8_run (sp : Nat) (e : Env) :
    ∀ (t : Tree) (site : Nat) (w : Nat → Nat), t.low8.run sp e site w = t.run sp e site w
theorem Tree.low8_value (sp : Nat) (e : Env) :
    ∀ (t : Tree) (site : Nat) (w : Nat → Nat),
      t.low8.value sp e site w = (t.value sp e site w).map (· &&& 255)
```

The cut tree makes the events of the linked method and returns the low
byte of what it returns. So on x86-64 `G` is a statement about that
byte, and nothing is said of the rest of the word. The readers follow
`MOV` of a literal to a byte register and to a doubleword in memory
for this.

A method in a read shape whose instructions the readers do not follow,
or whose linked body does not agree with its step, refuses the
artifact proof, as every linked entry does.

Assumed: the premises of `Answers`. `Sep`: the state words share no
byte with each other or with the receiver's pointers to them. `Apart`:
no given word shares a byte with either. `Lives`: the routines the
method calls leave the state, the pointers and the given words
unchanged, and an allocation returns memory that shares no byte with
any of them or with an earlier allocation, which later calls leave
unchanged. That last is the allocator's contract and is not proved
here. A given word is taken to be a word of the record the model
names: that the pointer in the register is the request the caller
meant is the caller's. Not covered: the method's callers, the dispatch
that reaches it, a second request that arrives while the first is
running, and Wasm32.

### A claim about one invocation on its linked method

Some claims are about one invocation of a method: `ensures(all G, P)`
where `P` relates a method's result and the state it leaves to the
state and request it started with, and `refines(all G, f)` where a
member of `G` is a method with a step. The model proves such a claim
from the method's step. Its theorem `c_N` says that for every state
and every request the invocation gives a state and a reply that
satisfy the claim's condition.

Where the linked check holds the method to its step, the claim is
bound to the linked method. What the method owes is

```lean
def HaleTrace.Upholds (p : Pointer) (self sp : Nat) (allocs : List Int) (scope : List Cell)
    (regs : List Nat) (givens : List (Nat × Int)) (t : Tree)
    (P : List W → List W → Reply W → Prop) : Prop :=
  ∀ (e : Env) (m0 m' : Mem), Sep p (e.reg self) m0 scope →
    Apart p (e.reg self) m0 scope e givens →
    Lives p (e.reg self) m0 scope allocs (fun b => ∃ g ∈ givens, b = givenAt e g) m0
      (t.run sp e 0 fun _ => 8).1 m' →
    ∃ r : Reply W, r.delivered m' (t.value sp e 0 fun _ => 8) ∧
      P (state p (e.reg self) m0 m0 scope ++ inputs e m0 regs givens)
        (state p (e.reg self) m0 m' scope) r
```

On every run replayed on the memory it started with, the run delivers
a reply, and `P` holds of the state words at entry followed by the
inputs, the state words the run leaves, and that reply. The premises
are those of `Answers`, and the statement names no instruction.

`c_N_method_M_linked` is `Upholds` for the method with function id `M`,
with `P` the claim's own condition. `hclaim_N_M` states it over the
same numbered words as `c_N`: the state words at entry, the request,
the state words after, the reply. A reply that is a record of one word
is that word. The theorem is `HaleTrace.Answers.upholds` applied to
`handles_M` and to `c_N`, by way of `functional_retry_M`, the model's
proof that the invocation `c_N` speaks of and the step `handles_M`
speaks of are the same function. Nothing about the claim is proved a
second time on the instructions: the linked method does the step, and
the step satisfies the claim.

A `refines` claim says one thing more. Where the group's reference is
`f`, the condition includes that the reply is `f`'s body, as the model
records it, evaluated on the state words at entry and the request.

Each bound claim is a row of `artifact.bindings` with the ordinal, the
method's `function` and `symbol`, the `theorem`, `execution` naming
`handles_M`, and an `observation`: `method-commit-and-word` for a
method that returns a word, `method-commit-and-receipt` for one that
replies a record of one word, `method-commit` for one that replies
nothing.

An ordinal is bound only when every invocation its evidence speaks of
is of a method whose row in `artifact.methods` is `linked`, whose
state words are the fields the model lists for it, in the model's
order, and for which the model has a theorem that ties the invocation
to the step the method is held to. Any other ordinal keeps its
model theorem, is listed in `coverage.model_only_ordinals`, and
refuses nothing.

For each bound invocation claim, package ingestion compares the complete
set of `Functional.invoke_M` occurrences in the imported model statement
with the method IDs in its bindings. Each ID needs a unique entry.
Native entries require a linked step. Wasm can prove an invocation
directly without a separate step. A step required by a repetition
proof still has to be present. The linked theorem must use the model
claim directly and, for a refinement, the reference member proof.
On native targets the audit follows the method tree, the claim relation,
`handles_M` and its reply definition. On Wasm it checks the service tree,
locations, invocation dependency and word or record premise. The reported
observation must agree. This checks the assignment of existing proofs
to methods. It supplies no additional evidence about physical layouts,
external effects or the source-to-model translation.

For a native state-only invocation, the step equality uses the same
absent response as the model (`none` for an optional word or `()` for
an empty record). The linked postcondition observes only the commit.
There is no claim about a returned word.

`tests/lean/verification/settings.hl` has four such claims. `prior`
holds the seam `Panel::commit` to the reference `previous_level`.
`receipt`, `stored` and `value` relate the handler `Panel::apply`'s
reply and the state it leaves to the state and the request it started
with. All four are bound on Linux x86-64 and macOS ARM64.

Assumed: the premises of `Answers`, as above. Not covered: everything
`Answers` does not cover. The theorem is about one run of one linked
method. It does not say the claim holds of the program's executions:
the method's callers, the dispatch that reaches it and a second
request that arrives while the first is running are outside it, and
`coverage.whole_program` stays `false`.

### Linked session handlers

For a checked literal-key `exactly_once` law with `session`, `hale-session-v1`
resolves the private subscription wrapper of the keyed handler. On
Linux x86-64, macOS ARM64 and Wasm32 the reader follows the wrapper one
instruction at a time from its entry and builds a tree of the loads,
stores and calls it performs and the tests it branches on. Registers
or locals hold terms over the incoming arguments, the values loaded
and the results of calls. Each target has its own instruction reader. The tree and the
check are the same. Lean then holds every path of that tree to the
handler's rules:

* Every returning path is one of three. The receiver's retired word
  read as nonzero. Or the marker byte read as set. Or the marker read
  as unset, and then the path published, the result tested nonzero and
  the marker was stored. A path that returns having decided none of
  these is refused, so a wrapper that just returns, or that skips the
  publication, is not accepted as the handler.
* A path publishes at most once, and only where the marker test said
  unset.
* The publication's arguments are the reply subject in a read-only
  mapping, the address of an eight-byte frame word that holds the key
  literal, the length 8, the key and a zero high half of the key.
* The only store through a pointer is 1 to the marker, once, after a
  publication whose result tested nonzero.
* A publication whose result tested zero ends in the root panic and
  never reaches the return. The root panic is called nowhere else, and
  nothing follows it on its path.
* Every other call resolves to an arena routine, the observer note,
  the runtime's stop routine or the receiver's reclaim routine.
* No path meets an instruction outside the interpreter's set or a
  branch out of the function's window, and each return finds the stack
  pointer and the callee-saved registers as at entry: RBX, RBP and R12
  to R15 on x86-64, X19 to X30 on ARM64.

No fixed byte sequence is compared, so the proof does not depend on
the target CPU's instruction scheduling. The tested tunings are
`x86-64`, `x86-64-v3`, `portable`, `skylake-avx512`, `znver3` and
`znver4`, and `scripts/verification-cpu-matrix.sh` repeats the check on
any list of them.

The check is decided on the tree, and a theorem carries it to every
run. A run supplies the registers at entry, the word each load returns
and the result of each call. `check_sound` proves, once, that a tree
the check accepts follows the live-session protocol on every run, and
`c_N_runs` states that for the linked wrapper. The protocol is the
function `HaleTrace.accepts`, a monitor that takes a run's events in
order and refuses the run at the first one it does not allow:

* The first eight-byte load at the retired word's address is the
  retired read, and the first one-byte load at the marker's address is
  the marker read. Neither can be passed over, and a later load of the
  same word does not replace it. Every other load passes.
* A publication needs a marker read as unset, well-formed arguments,
  no earlier publication and no store before it.
* The one store is 1 to the marker, after a publication whose result
  was nonzero.
* The root panic needs a publication whose result was zero and no
  store, and no event follows it.
* Any other call is to one of the known routines.
* A run that returns called no panic and returned in one of the three
  ways above. A run that halts halted in the root panic. No run ends
  at an instruction the reader could not follow.

A run names addresses as machine words, so two terms of the tree can
name one address. Until the retired read has happened, the check
refuses an eight-byte load at any address it cannot show to differ
from the retired word's, and it does the same for one-byte loads and
the marker. The only addresses it takes as different are the
receiver's own plus another offset below 4096.

`accepts` is stated on a run's own events. `run_serves` ties it to
`HaleSession`, the model the claim was proved in, where a worker that
holds a live receiver publishes a reply if the ledger is unset and
then stores the ledger, and publishes nothing if it is set. An
accepted run that returns, on a receiver whose retired word read as
zero and whose marker read as the model's ledger, made exactly the
publications the model's worker makes, each with the handler's
subject, payload and key, and the model ends with the ledger set and
the receiver released. That the marker byte stands for the model's
ledger is a premise.

An accepted run that halts in the root panic has a separate terminal
outcome. `c_N_abort` applies `run_aborts` to the linked wrapper. Its
single well-formed dispatch attempt saw an unset marker and returned
zero in the low four bytes. The wrapper made no marker store and the
run cannot also satisfy the return rule. For a held receiver whose
ledger agrees with the marker, `HaleSession.Aborts` records the old
marker, the attempt and the replies an external observer saw. It has
no next worker state. The delivery contract constrains the replies
attributable to the failed call. `noDelivery` preserves reply history.
Without this premise a visible reply is consistent with the same
failure. Neither the success theorem nor the abort theorem establishes
durable recovery. The linked entry names the theorem in `runtime.abort`.
Ingestion audits the execution, abort and ownership roots separately.

What stays trusted is the reader: its
translation of each instruction into the tree. The premises are
these. The arena and observer
routines neither publish nor write the receiver. A call that receives
a frame address writes only the words this function stored there,
never its saved registers or return address. The marker does not
change between its read and the publication. The marker is the
receiver's first field and the retired word is at offset 32 on native
or 24 on Wasm32. The payload literal is the key, and the key fits in
31 bits on x86-64 and Wasm32 or 16 on ARM64. The native readers discard the
wrapper’s stack words on calls because a callee owns its incoming
argument words. A store keeps
only the bytes it writes: a literal is truncated to the store's width,
and any other value stored narrower than a word is not followed.

When a drain or a failure is latched on the receiver, the wrapper goes
on to the runtime's stop routine or to the receiver's reclaim routine
before it returns. The check follows those paths as well and resolves
their calls, so a publication placed there is refused. It claims
nothing about what the two routines do. The live-receiver premise below
excludes those executions.

On Wasm32, `WasmTrace.lean` resolves the wrapper and runtime callees by
linker name, function index and signature. It follows the operand stack,
locals, empty blocks, branches, loads, stores and calls for up to 512
instructions per path. The receiver is local 0. The marker is at byte 4.
Global 0 holds the mutable shadow stack pointer. The environment uses
index 128 for its entry value, outside the admitted local indices.
The reader follows stores into a private frame and discards its known
contents when a frame address escapes to a call. A callee without a
frame argument must have no access to the frame, including through a
retained alias. Stable local routing, the correct queue and serializer
and the behavior of the local dispatch routine are runtime contracts.
The linked profile requires a single integer key as the entire reply.
A wider payload keeps its model theorem and leaves independent entries
eligible. A failed check on an eligible wrapper fails the package.
Normal return requires
the shadow stack pointer restored. Address arithmetic on frame pointers
stays within 4096 bytes below the incoming pointer. Defined accesses,
sufficient disjoint shadow stack space, preservation of the stack
pointer across calls and stable subject bytes from the checked data
segment are premises. The other immutable i32 globals used by the
wrapper are read from the module.

A Wasm branch on a byte tests for nonzero. The shared monitor tests
whether the marker equals one. `WasmSession.lean` uses a normalized tree
for the check and proves that its run agrees with the original under
`Canonical`, which requires the bytes actually tested as Booleans to be
zero or one. `c_N_runs` is about the original tree. `c_N_serves` applies
`run_serves` to each normal return under that same premise. For a
terminal run, `c_N_abort` uses the original tree and the same canonical
byte premise to establish `HaleTrace.Stops`. Both outcomes use the
shared protocol. The dispatch implementation and the transport remain
outside the proof.

On Wasm32 a request sender is an independent entry. The projection
records the resolved function id of a local, parameterless unit method
whose only statement sends a literal message or raises. It excludes
conditional sends. The session check supplies the request topic,
subject and integer key. A called method with exactly that one field
in its payload is retained under its ordinary receiver ABI. Selection
uses the same model rows at build and proof time. Unsupported senders
leave the worker binding intact. A missing or damaged selected entry
fails the check.

`WasmSubmit.lean` uses the wrapper reader on the method's own body.
For arbitrary load values and call results, `c_N_sF_runs` proves one
dispatch with the checked request subject, length, key, high half and
shadow-frame payload. It uses `HaleTrace.Spec.good` and
`HaleTrace.publications`. Other than arena calls and loads, the allowed
success path is a dispatch returning nonzero in its low four bytes,
then a queue drain and a normal return. The failure path has a zero
result, root panic and a terminal outcome. The method cannot store
outside its private frame.

Under the local insertion contract, `c_N_sF_submit` relates that
successful dispatch to `HaleSession.advance .submit`. One request
becomes pending at the insertion point, with the visible history
unchanged. The drain can change the state before the method returns.
`c_N_sF_stop` records the failed attempt without making any assertion
about visible delivery. Both statements require a stable subject and
local route, correct queue and serializer, preservation of the private
frame and stack pointer, and the arena and runtime call contracts.
The entry theorem does not count invocations by a caller or prove
that a drain schedules a worker. The manifest keeps each call site
separate from the proof of the called entry.

`c_N_sF_paired` counts the actual calls to the dispatch routine in
any finite list of matched, returning sender and worker invocations.
The checker traces the queue argument of each dispatch and drain to
a four-byte load from a common address. The runtime must keep the
correct queue in that slot and supply the serializer. The receiver starts
idle with no pending work. Each drain is assumed
to schedule its corresponding handler before the next send, on the
same live receiver. The first marker read of each worker agrees with
the state after the previous commit. Under those premises the request
count is the list length. The reply count is one for a nonempty list
starting with an unset marker and zero otherwise. This uses the shared
submission, acquisition, publication and storage transitions. It gives
no scheduling guarantee and makes no claim about intervening writers.

The linked theorem, `HaleTrace.live`, says three things: the wrapper
decodes to the handler for the claim's key, the source rule is that
handler's rule, and the session model's theorem about every interleaving
then applies. The model is the one `scripts/check-runtime-models.sh`
replays on its own, and the linked proof adds no definition to it.
The model relates a machine with pending work and separate
worker acquisition, publication and marker-store steps to the source
session. Threads may submit requests during the publication gap, but
only the holder can finish the update. Induction over arbitrary finite
interleavings gives the same visible history and at most one
publication. The observation is a successful local publication for a
single key. This relies on exclusive receiver access, a live receiver
with a valid Boolean, stable routing and runtime data, successful
arena operations and the local dispatch contract. It does not prove
queue implementation, worker scheduling, eventual completion or
survival across crashes.

### Wasm32 session entries with runtime keys

For a private collection under `HaleHistory.Keyed.Checked`, the Wasm
binding takes flat requests and replies, unbounded local topics
with exhaustive routing, one called sender and one serialized worker.
The sender has a receiver in local zero and one to 32 signed
64-bit arguments. The worker has a receiver and a pointer
to a queue-owned copy. See `tests/lean/regressions/wasm-runtime-keys.hl`.
The driver supplies examples. No proof depends on their values or order.

* `c_N_submit` interprets the retained sender. It checks the subject,
  every payload word at the dispatch pointer, the byte count, both
  key halves and the drain. `c_N_queue`
  traces the queue arguments of both dispatches and the drain back to
  a common four-byte load slot.
* `c_N_runs` interprets the worker. The live receiver has an intact
  child link and zero quarantine and drain words. Membership uses the
  stack copy of the input ID. A hit returns without publishing or
  inserting. A miss publishes that ID and inserts a record with that
  index into the same table. A store outside the private frame, a stop or
  reclamation cannot be hidden on either path.
* `c_N_paired` relates these two runs to the source delivery step.
  It checks the copied request and every published reply field and
  preserves every other key. `c_N_bytes` relates a finite series
  of matched invocations to the shared history, including the ordered
  list of actual reply key operands. Both lists are newest first.
  An absent operand has its own observation. Each key has exactly one
  publication if delivered and none otherwise.
* `c_N_arguments` witnesses a matching delivery for any prior state
  and any assignment to the sender arguments. The source history
  records just the key of each submission. `c_N_possible` constructs
  matching runs for every finite history.
  A traversal proposes host replies at the actual loads and calls.
  The existing tree interpreter checks the resulting environments,
  including queue operands, payload copies and membership outcomes.
  The witness uses disjoint addresses. The refinement theorem still
  quantifies over all addresses and runs satisfying its assumptions.
  Existence in the abstract interface proves no real scheduler,
  allocator, transport or set implementation correct.

For a distinct request ID, the checked source rule carries the
identity of the topic fields and collection index. The argument
supplying the published key must have that same declared type. `c_N_identity`
uses the source rule's `Identity` domain on histories and replies,
and relates the actual ordered key operands to the underlying words.
The host still supplies the typed input and the initial queue state.
See `tests/lean/verification/identity_wasm.hl`. Its two imported
32-bit pieces per ID and the host's choice of values remain outside
the sender proof.

For a single unconditional method send, the source projection
records argument positions and integer constants by function and
publication site in declaration order. The Wasm reader checks the
corresponding locals after the receiver. For example, in
`tests/lean/regressions/wasm-warehouse.hl` two arguments have the
same distinct type. The three stored words must come from locals
2, 1 and 3, and the dispatch key must come from local 3. The queue
contract relates the entire dispatched frame to the delivered copy.
Calls of the sender from the run hook remain outside this proof.

A missing or differently typed publisher leaves the session claim
at the model. A checked worker can still supply `c_N_runs` and
`c_N_receives`. The latter starts with a delivered message and
relates the worker's actual calls to a single delivery and its reply
operands, without establishing where that message came from.

For both the sender and the reply, the proof reads successive
eight-byte words from the frame starting at the pointer passed to
dispatch. The most recent word at each address determines its value.
An earlier matching store cannot justify an overwritten reply.

The worker proof also covers multiword requests. A set or a hash
map can receive the original message or a stack copy. In both cases
the key pointer must select the index within the passed value.
A flat payload can include several fields of the same nominal type. The payload contract supplies declaration
order. Each field must resolve in the checked record and have the
signed 64-bit carrier. For a reply from a request field the declared
domains must agree. An integer literal requires an ordinary Int slot.

`c_N_runs` checks the lookup, every published word in declaration
order and the arguments to insertion. For a copied value it requires
a write to every word of the exposed row and reads the inserted key
at the index offset in that frame. Only the key of the stored record
is observed. `c_N_receives` includes the fields of every actual
publication. `c_N_accepts` witnesses the abstract host predicates for
each prior state, ID and assignment of the other input words. A real
host still needs to establish these predicates for its addresses.
The map examples in `stamps.hl` and `identity_session.hl` use several
publications in the run hook. Their worker proofs give no sender
binding, and the session claim remains at the model.

The host supplies a validated module with defined accesses, a
disjoint shadow stack, stable subject data, a nonzero stable queue,
faithful local routing and copying without remote fanout, and a
private initially empty collection with
successful lookup and insertion by word contents. Each hidden load
or arena call must preserve the observed state. Publication must
succeed and insertion must complete without interruption or reentry.
Transport events, including refusals before publication and lost
acknowledgements, require their own transition witnesses. The proof
does not establish which invocations are scheduled, receipt by the
listener, survival across restart or either graph claim about loss.

## The transition system (F.69, LN4; F.41)

The temporal tier of the claims (RFC #2332, Tier 2) reads a program as a
transition system, `Sys`, built from two relations of the model that
F.40 reserved and F.41's second phase fills: `runs_under`, on whose
authority each instance runs, and `transitions`, the transition each step
of the program is (`spec/model.md` § Relations).

### Principals

A program declares the principals its loci run under, and a locus names
its own:

```hale
principal operator holds reviewer;
principal reviewer;

@runs_under(reviewer)
locus Review { … }
```

A locus that names none runs under its owner's principal; a root (the
main locus, a locus `fn main` builds) is owned by the program, whose own
principal, `program`, holds every declared one. `holds` is grant-only and
transitive, as a role's `includes` is. The check refuses a principal
declared twice or named `program`, a `holds` or a `@runs_under` naming an
undeclared principal, a `holds` cycle, and a locus whose `@runs_under`
names a principal that some principal its owner runs under does not hold
(§ Structural & design rules). The model states one `runs_under` row per
statically exact instance, down the `owns` tree. `principal`, `holds`
and `runs_under` are contextual words.

### Steps and their transitions

A **step** is something the runtime does to one instance as a unit:
`fn main`; an instance's params settling (the calls its defaults make,
while its fields are built — before a later field exists, before its
`birth`); its birth (`birth`); its `run`; a delivery of a
subscription, its handler run to completion; its teardown (`drain`, then
`dissolve`); an `accept` or a `release`; a failure handler; a surface
row's handler called from outside; a message arriving from outside on a
topic bound to a transport. Its **transition** is what it does that
another step can see: the subjects it publishes, each `lo..=hi` times on
a completed run, the loci it builds outside the static tower, and the
fields of its locus it writes. A literal `fn main` writes for a root of
the tower is that root's birth, as many of them as the tower holds roots
of that locus and each a top-level statement's whole value (`App { };`,
`let a = App { };`); a further or a repeated one (`App { }; App { };`, or
one in a loop) is a spawn of `fn main`.

- `hi` follows the call rows from the step's functions: a send counts
  once, a send in a loop, a call in a loop or a call through a recursion
  without bound, and the conformers one interface call fans out to are
  alternatives (the largest counts). A call an evaluated default makes —
  a callee's omitted argument, which its caller evaluates — is no call
  row; the construction rows state it, charged to the caller, and the
  walk follows it too, any number of times.
- `lo` counts the step's own **definite** sends: a send of a name, a
  field path or a literal, with no `or` disposition, that is a top-level
  statement of the body after statements that are themselves such sends
  or `let` bindings of such values — nothing before it can leave the
  body. Any other send counts toward `hi` only. A locus's settling row
  reaches every callee of a call its defaults' code makes (in the
  data-dependence graphs: an interface call by each conforming method; a
  call the graphs cannot follow makes the row `unknown`) and of a call an
  omitted argument there makes; it spawns every locus a literal in its
  defaults builds that the static tower holds no instance for (counted
  per param against the tower's instances at the param's slot and below
  it through the fields those literals set — `Reader { inner: Pinger { }
  }` is the tower's `App.reader.inner`; a locus something builds
  outside the tower, and a locus with no instance in it, holds no slot,
  since an instance built so has no tower children); and its sends
  are without bound and never definite: a default may call a helper any
  number of times, through omitted arguments of the helper's own, and a
  literal that supplies the param calls it never. A count past the row's
  range is unbounded.
- A step that reaches a function whose calls or publishes a hole hides
  (a computed subject, a call through a function value or an untyped
  receiver, an `on_failure` body, an open interface) is a row whose
  `unknown` names the function and the reason. It is never left out, and
  the system reads it as publishing anything.

### The system

`Sys` is a finite list of steps over natural-number counters; a state is
a valuation of the counters, all zero at the start:

| counter | counts |
|---|---|
| `published(s)` | messages put on subject `s`: the program's sends and arrivals from outside |
| `pending(j)` | messages subscription `j` holds for its locus's instances, not yet handled |
| `delivered(j)` | deliveries of subscription `j` its handler has taken |
| `owed(t, s)` | sends of `s` a step of transition `t` has begun and not yet made |
| `born(L)`, `ran(L)`, `ended(L)` | births, `run`s begun and teardowns of instances of locus `L` |
| `settled(L)` | instances of `L` whose params' defaults have been evaluated |
| `spawned(L)` | instances of `L` built outside the static tower |
| `main` | whether `fn main` has run |
| `torn` | whether a teardown or a recovery has begun |

A step has a guard, a conjunction of linear atoms `Σ cᵢ·xᵢ + k ≥ 0`, and
moves each counter by an amount in an interval `lo..=hi` (`hi`
unbounded where a send repeats without bound). Every transition row is a
step:

- an instance's params settle once, at any time (`settled(L) ≤ n − 1 +
  spawned(L)`): a default can run before an earlier sibling's birth is
  over, and before a later sibling exists;
- a birth of an exact instance follows its predecessor in the static
  tower's birth order (each params field in declaration order, its
  subtree first, the parent last — spec/semantics.md § Birth order is
  load-bearing) and adds one to `born(L)`; a locus built elsewhere is
  born once per spawn (`born(L) ≤ n − 1 + spawned(L)`, `n` its exact
  instances);
- a `run`, a teardown and a served call need an instance born and not
  torn down; an `accept`, a `release` and a failure handler need
  nothing — a child is accepted, and can fail, while its owner is still
  being built (its params settle before its `birth`); a teardown and a
  failure handler set `torn`; `fn main` runs once;
- a delivery of `j` needs an instance of its locus born and not torn
  down and a pending message, and moves `pending(j)` by −1 and
  `delivered(j)` by +1;
- what a row sends is **owed**: `owed(t, s)` grows by the row's
  `lo..=hi`, and the loci it builds add to `spawned`;
- a row whose outputs are `unknown` owes every subject any number of
  sends, and may spawn any locus.

**Each send is a step of its own.** It needs one owed send and pays it,
adds one to `published(s)`, and adds to `pending(j)` of each
subscription whose pattern matches `s`: exactly as many as its locus
has instances when every one surely takes it — an unkeyed subscription
with no queue bound, of a locus whose instances are exact and each born
before any instance of the sender (or the sender's own single
instance), sent by a row that runs once its locus is born (a birth, a
`run`, a delivery, a teardown, a served call: a default, an `accept`, a
`release` or a failure handler can run while its owner's params are
still being built, before a later field is constructed), and nothing torn yet (the
send is two steps, `torn ≤ 0` and `torn ≥ 1`) — and anywhere from none
to that many otherwise; none to
unbounded for a locus whose population is open. A handler's sends
happen while it runs and another thread's steps interleave with them:
with one step per send, every such interleaving is a run of the system,
and a send moves its counters together, as the program does. A send
step may come later than the program would make it, which only adds
runs.

**What is abstracted away**, and never read by a claim over `Sys`:
payload values and keys, the order within a queue, which instance of a
locus takes a delivery (the counters are per declaration, summed over its
instances), the values of locus state (a transition's `writes` names
them), and time. A subscription holds what was published to it from its
instance's birth (the lifecycle's readiness rule retains a message
published before its instance is ready).

`Sys` is derived for every model (on `dna/host`: 503 rows, 770 steps,
1,993 counters, in about 15 ms; `dna/core`: 362 rows, 550 steps, 1,376
counters, 10 ms).
HaleCore defines it for the generated package (`HaleCore.Sys`, package
schema 8: counters by index, linear atoms, steps with their guard,
bounds and teardown mark, and `Sys.Reach`, the states reached from the
start); a package states `Model.sys` for a program with a temporal
law (§ Claims as theorems: the `sys` table and the `always`, `before` and
`apart` claims), and it is empty otherwise.

## Fleet composition (GH #408 Phase 1)

A **fleet** is a named deployed system of application *instances* —
not "every main in a repository". It is declared in source, as a
`fleet locus` in a seed of its own (below); `hale fleet check|dump
<fleet seed>` composes the instances' **artifacts**, never source.

That distinction is the design. A source-merged "super-main" would be
unsound in both directions: an unbound topic is in-process by
default, so merging two binaries makes matching publishers and
subscribers look locally connected when no deployed route joins them;
deploy-time routes that exist only in configuration would not appear
at all; and calls, which cannot cross a process boundary, would
become ordinary reachability. So **matching wire identities establish
compatibility; only a fleet's binding creates a fleet edge.**

A fleet names exact, finite instances. Autoscaling ranges and wildcard
discovery are not its contents: a bounded range is not one truth value
for a cardinality claim.

Composition:

1. **Validate every component.** Integrity before meaning: the
   whole-body `artifact_digest` is checked first, because
   `shape_hash` covers the model half only and cannot vouch for the
   `topics` rows the join reads. Then the `semantics` version, then
   the component's own `verdict` — local law is a precondition of
   fleet admission, and an artifact that fails it is not admissible.
2. **Namespace under the instance id.** `oms-0::Oms::on_intent`. An
   application type is not a deployed instance, and cardinality,
   witnesses and multiple instances of one artifact all need that.
3. **Retain interiors.** Calls stay strictly within one instance;
   there is no cross-process call to invent.
4. **Join on the wire identity** — `(subject, payload_hash)`, never
   the local topic name, which can mean different shapes in different
   applications. Endpoints that disagree are a fleet that cannot be
   formed. A topic with no declared `subject:` is not portable and is
   rejected on a route.
5. **Insert route edges explicitly**, so a cross-process hop keeps
   its boundary rather than collapsing into a direct call.
6. **Propagate unknowns.** Uncertainty in a component stays
   uncertainty in the fleet: it may add paths, never delete one.

`fleet_shape_hash` covers the model half — instance identities and
cardinalities, routes and their wire identities, component shape
hashes, the composed relations. Provenance and unknowns stay outside
it, mirroring the application artifact's split: moving source must not
change the identity of a deployment, but a changed transport or a
second instance must.

### Reusing a claim after composition

`lean/HaleCore/Language/Composition.lean` proves the following conditional
rules. They use HaleCore model rows after identity qualification. A
component's local index has meaning only in its own artifact. Joining
components must preserve the resolved identities of functions, groups,
topics and instances in a common table.

| Existing evidence | Sufficient condition for reuse |
| --- | --- |
| Exclusion of a destination or effect | A filled hole changes outgoing edges only at functions unreachable from the selected roots. Each new root was already a root and a newly forbidden observation on the old reachable region was already forbidden. |
| Exclusion across a join | A region containing the roots misses the destination. Every component keeps selected steps inside it and every new selected route does too, after masking. Every edge is accounted for. |
| `only edges` | Every relevant edge is covered by a component's grant proof with the corresponding memberships, or checked against the grants at the join. |
| Application endpoint | The witness remains in the group and keeps its endpoint. A fleet needs a deployed witness on the correct side of a matching route with a nonempty opposite side. |
| `cover keys` | Group membership and the entire registration list for the topic are unchanged. A new explicit match outside the group can take a key away from a fallback inside it. |

`Language.Substitution` constructs a joined certificate when a filled
hole **is reachable**. `Composition.Part` carries the model slice,
claim and certificate used by an existing check, plus a function
mapping local function indices into the joined table. `compose?` takes
a list of those parts, the joined model and the desired claim. It
accepts group and direct-effect exclusions. It checks all of the
following conditions.

1. Each part has a `Cert.closure` accepted by `HaleCore.check`. Its
   region consists of the unmasked, phase-selected roots and that
   closure, qualified into the joined table.
2. Each selected joined root is a qualified part root. Every selected
   step out of the union of the regions either goes to a part root or
   matches the qualified endpoints of a selected step from a part's
   region. These tests include callback cycles and new route edges.
3. On each supplied vertex any forbidden joined observation must
   already be forbidden in the supplying part. This includes paths of
   length zero. Group membership and direct effects are checked in
   their own tables.

On success `compose_checked` establishes that the ordinary checker
accepts the returned closure. `compose_sound` derives the joined law.
The result can itself be a part. Failure leaves the claim open to
other evidence. Even a safe join can fail these sufficient conditions,
for example when it adds a root in a part's interior. Only parts used
for this claim need to be supplied.

For visible frames and queued senders, `compose_group_runs` and
`compose_effects_runs` check the union of the contracted and detailed
edges in `Execution.combined`. They require the existing lower-row
derivation and equality of the selected source roots before masking.
They cover every in-scope frame history followed by a selected
detailed suffix. Qualification and matching selected endpoints suffice
for these reachability claims alone. These checks do not establish
routing policy, wire identity or behavioral equivalence.

`Fleet.count_sound` uses one row per distinct deployed instance for
a resolved wire subject and direction. The lower bound counts known
hits. The upper bound adds every as yet uncounted instance lacking
the relevant completeness. For every completion of those rows a
decided comparison is correct in both directions. An undecided
comparison supplies no verdict. A second possible publisher can
preserve a minimum of one while reopening equality to one.

For the same population, `Fleet.narrows` checks distinct instance ids
and compares rows by identity, allowing reordering. Every known hit
must remain known and every new possibility must have been possible
before. `Fleet.prior_completion` shows that any completion of the new
rows also completes the old rows. `Fleet.count_stable` preserves every
decided equality, upper bound or lower bound, including refutations.
Adding or removing a replica requires a fresh count.

These results are checked by `lake build` in `lean/HaleCore`. Artifact
admission, identity qualification, coverage of changed sites, route
construction and completeness flags remain premises. The compiler
still evaluates fleet claims on the joined deployment. Changes to
key routing, cardinality, loss policy, reachable effects, scheduling
or state transitions require fresh evidence for the claims that
depend on them. No theorem here certifies per-key broker subjects,
message delivery at runtime or extraction from artifact bytes.

### The fleet locus

A fleet seed declares one `fleet locus`, a locus KIND beside `main`:

```text
import "../desk" as desk;
import "../venue" as venue;
import "../shared" as t;

fleet locus Prod {
    params {
        orders: desk::Orders;
        gw: venue::Gateway;
    }
    placement {
        orders: host("box-a");
        gw: replicas(2);
    }
    bindings {
        t::OrderRequest: unix("/run/orders.sock");
    }
    claims {
        one_desk: count publishers(topic t::OrderRequest) == 1;
        no_return: forbid reaches(gw, orders);
    }
}
```

It is a locus kind and not a typed param because a fleet is checked as
one graph (the routes between its instances, the claims across them)
and never runs itself; a param is a thing a running program holds.
`hale check` judges its laws and `hale build` refuses it (`fleet locus
Prod` is checked, never built) before it chooses any entry path, a
`fn main` or an export-only wasm module alike: a fleet runs as its
instances, each built from its own seed. So a fleet seed holds its
fleet and its imports and nothing else: the check refuses any other
declaration of the seed's own (a `fn`, an `@export fn`, a `locus`, a
`main locus`, a `type`, a `target`, …), since nothing in it is ever
built; a program to build is a seed of its own. The fleet seed is
never merged with the seeds it imports: those are its instances, so its
laws are judged over its own source and what each import declares (its
`main locus`, its loci, its topics and their subjects), read from that
seed's own files; `hale check <fleet seed>` reports them, and `hale
fleet check` checks each instance's seed as it cuts its artifact.

- **params** are the instances: each names another seed's `main locus`
  through the fleet seed's import (`alias::Main`, or `Main` bare from
  an import list, spec/projects.md) and takes no value. A param naming
  a locus that is not its seed's main, a locus of the fleet seed
  itself, or nothing an import declares is refused. A seed
  declares at most one fleet.
- A name the fleet spells through its imports, a param's main or a
  binding's or a claim's topic, resolves through the rename and
  re-export rows the compiler builds for the same imports (GH #1987):
  a name an import list brings in bare (`import "../desk" as desk {
  Orders };` then `orders: Orders;`, a topic renamed `{ OrderRequest as
  Req }` then `Req: unix(…)`), and a name an imported seed re-exports
  from its own import list (`api::Gateway`, where `api` lists `Gateway`
  from `venue`), whose instance is built from the seed that declares
  it (`venue`). A name the rows do not answer resolves against what
  the alias's own seed declares, as before the rows; the fleet's own
  declaration stays out of the link, so a binding's adapter spelled
  through an alias only an instance's seed imports
  (`nats::NatsAdapter`) is still the instances' concern. Only an
  import list's own refusals (an item the library does not declare, a
  listed name that collides) are the fleet's.
- **placement** is a default per param: `host("<name>")`, one instance
  on each of several hosts (`host("a"), host("b")`), or `replicas(<n>)`
  (n ≥ 1) on no named host. A host is one name of letters, digits,
  `.`, `_` and `-`, not starting with `.`, never a path (a render
  writes each host's description into a directory of its name). An
  instance is a process, and its id is
  `<param>-<i>`: `orders-0`, `gw-0` … `gw-(n-1)`. The habitat's
  allocation rows bind instances to hosts; the placement block is what
  they default to (`hale deploy render --placement`, below).
- **bindings** wire the instances, in a main binding's shape: each
  names a topic with a declared `subject:` (a local wire name joins
  nothing) and the route's transport. Constraints, codecs and hubs are
  the instances' own bindings and are refused here.
- **claims** are the fleet tier's forms, each group operand an instance
  param (a group of every instance of it): `forbid reaches(A, B)
  [avoiding G]`, `only edges A -> B { … }`, `require publishes|subscribes(some
  G, topic T)` and `count publishers|subscribers(topic T) == | <= | >=
  N`, which counts deployed instances. The other forms quantify inside
  one program and belong in its main; `adopt` is refused.

**The `deployment` rows.** `hale fleet check <fleet seed>` checks the
seed, cuts each instance seed's artifact into the workspace's cache
(`.hale/fleet/<the fleet seed's directory>/<param>.topology.json`,
under the nearest `hale.toml`), and derives the
deployment as rows (spec/registry.md, `deployment`): the components
(each param's main, its seed, its artifact and shape), the instances,
each component's placement default, the endpoints each artifact
records (topic, wire subject, direction, and the transport its own main
binds the subject to), and the routes. A route is derived, never
written: one per binding, from every instance whose artifact publishes
the subject to every instance that subscribes it, each end named by its
own artifact's local topic. The fleet's binding is the deployment's
configuration of the route; an end whose own main binds the subject
too must bind it over the transport kind the fleet's binding names. A
binding with no publisher or no subscriber among the instances wires
nothing, and is refused. Composition reads the rows as its one input —
the steps above, the claims below — so the seeds stay artifacts and the
fleet is never a merged super-main.

**The plan document is an export.** `hale fleet export <fleet seed>`
writes the rows as JSON, for whoever reads one: the fleet's name, each
instance (`id`, `labels`, `seed` relative to the fleet seed, `node`: its
host, `app_shape_hash`: its component's shape), each derived route,
the groups (one per param) and the claims. The same source exports the
same bytes. Nothing reads it back: no verb, manifest entry or DNA part
takes a plan as input.

```json
{
  "schema": "1.2", "name": "Prod",
  "instances": [{"id": "orders-0", "labels": ["orders"], "seed": "../desk",
                 "node": "box-a", "app_shape_hash": "df797a198bf3ff2d"}],
  "routes": [{"id": "t::OrderRequest", "transport": "unix",
              "publishers":  [{"instance": "orders-0", "topic": "t::OrderRequest"}],
              "subscribers": [{"instance": "gw-0",     "topic": "t::OrderRequest"}]}]
}
```

### The workspace's deployments

```toml
[fleets]
production = "fleets/prod"
staging    = "fleets/staging"
```

Each entry names a fleet seed; an entry naming a `.json` plan is
refused. `hale fleet check` with no seed checks every declared
deployment.
A repository usually has more than one, and checking whichever one
somebody remembered to name is the same partial-coverage problem
`--matrix` solves for entrypoints. Every fleet runs even when an
earlier one fails, and the exit status is the worst of them.
`--in <dir>` checks the fleets another workspace declares (a
candidate's worktree); `--if-declared` makes a workspace that declares
none a success that says so, for a step that runs on every workspace.

An instance's host is the node that expresses it (`hale node <name>`,
`spec/dna.md`); composition ignores it. `[dna] fleet = "<name>"` in
`hale.toml` names which declared fleet the DNA expresses.

`[fleets]` and `[environments]` are **separate axes** and a workspace
may declare both. An environment binds law to an ENTRYPOINT at the
application tier; a fleet is an ARRANGEMENT of deployed instances.
`production` in one need not mean `production` in the other, and
collapsing them would force every entrypoint's law to be a function
of some deployment it may not even appear in.

### Rendering a deployment (GH #1477)

`hale deploy render <path> --backend compose|kubernetes [--env <name>]
[--placement <file>] [--out <dir>]` writes a platform description of a
program's own placement, to stdout or to `<dir>/compose.yaml` /
`kubernetes.yaml`. `<path>` is a seed or a fleet seed. It is a pure
function of what the program already declares and of the allocation
it is handed, and it never builds, applies or contacts anything:

- the seed's checked topology (`hale check --dump-topology`): the
  `std::observe::Scrape` endpoint (host, port, path) and the bindings;
- the main locus's `std::observe::Probes` param, when its port is
  literal, defaulted, or `self.<param>` of a param whose default is a
  literal (the port the program runs on when nothing overrides it);
- a fleet seed's `deployment` rows: its instances, their placement
  defaults and the derived routes. Placement is the record's: the
  source declares each instance's default host, and `--placement
  <file>`, the allocation the habitat passes, binds instances to hosts
  over those defaults. The file is a JSON array of `{"instance",
  "host"}` rows (`"provider"` and `"role"` beside them, as the
  habitat's allocation rows export them, are accepted and not read); an
  instance the fleet does not deploy, and a host that is no single name,
  are refused, and an instance with
  no host in either is rendered for the host `local`, with a note. The
  render is **one description per host**, since the habitat applies
  each host on its own: a compose project per host (its `name:` the
  host; with `--out`, `<dir>/<host>/compose.yaml`; on stdout, one YAML
  document per host). Within a host, one compose service per instance,
  one Kubernetes Deployment per program with `replicas` the number of
  its instances there, and a compose `depends_on` from a route's
  subscriber to its publishers on the same host (`service_healthy` when
  the publisher holds probes, else `service_started`). A route that
  leaves the host is no dependency: each description it touches
  declares it, by its endpoints `instance@host` (compose's top-level
  `x-hale-routes`, a comment for Kubernetes);
- `[environments.<name>]`: `backend = "compose" | "kubernetes"` (the
  `--backend` flag overrides it) and `[environments.<name>.env]`, string
  values every rendered workload carries.

Probes render the compose `healthcheck` (GET `/healthz`) and the
Kubernetes `livenessProbe` (`/healthz`) and `readinessProbe` (`/readyz`);
a Scrape renders the published port and the `prometheus.io/*` pod
annotations. A program without the param renders no probe section and a
note says so on stderr; nothing is invented. A binding over a unix socket
or a ring names a local path, not a port, and publishes nothing. No
`HorizontalPodAutoscaler` is rendered: no environment key declares a
scale policy. Output is ordered by instance id and program name, so it
diffs. A directory with no `.hl` source (a repository) is refused: a
backend renders an organism's own programs, never a foreign heart's.

### Fleet claims (GH #408 Phase 2)

Claims over the composed model are written in the fleet locus's
`claims` block and lowered to normalized rows (the export carries
them):

```text
claims {
    orders_pass_oms: forbid reaches(strategy, gw) avoiding oms;
    one_order_authority: count publishers(topic t::OrderRequest) == 1;
    gw_receives_orders: require subscribes(some gw, topic t::OrderRequest);
}
```

A fleet group is a param, and quantifies over its **instances**; its
vertices are every vertex of those instances — the same projection an
application group makes from a locus to its methods, one altitude up.
An unknown name or an empty resolution is an error, never an empty
set.

- **`forbid_reaches`** walks the composed edge set: interior calls
  **including the through-stdlib contracted edges**
  (`calls_via_stdlib`), interior bus hops, and the derived routes.
  Reading only `calls` loses a path the component's own claims can
  see — a handler reaching its publisher through `std::http::Router`
  contributes no direct edge at all. `avoiding` masks a group's
  vertices out, which makes it the interposition form — any surviving
  path is a bypass, and `avoiding` may not name an endpoint of its
  own claim, since masking one deletes the domain being quantified
  over. An instance in **both** the source and target groups is a
  zero-length violation: the source already is the forbidden
  destination.
- **`only_edges`** grants by wire **subject**, not by transport
  address. There are no cross-process calls to grant.
- **`require_subscribes` / `require_publishes`** are structural
  deployment statements: some instance in the group exposes the
  endpoint **and a route connects it**. Both halves are load-bearing
  — checking only that the endpoint exists lets a fleet where nothing
  publishes a subject satisfy "the ledger receives fills", which is
  the one thing that claim is for. "Ledger listens for fills" is
  provable; "every fill is durably booked" is not implied by it.
- **`count publishers|subscribers`** in a fleet counts
  instance-qualified **endpoints**, a different sort from the
  application tier's declaration count: two components can each be
  individually legal while the deployment has two publishers, and
  `replicas(2)` of one publisher is two.

A claim names **exactly one** verb, and its row carries one: the
source grammar has no way to write two.

Fleet composition decodes each admitted component ONCE into a
typed interior (GH #476 Change 7) — the vertex universe, both
call relations unioned, the publish/subscribe rows, the topics
join surface, the component's own unknowns, decl provenance, and
the hashed endpoint identity — and composes from those typed rows
exclusively; no modeled fact is recovered from generic JSON after
admission. Route identity is ONE grain (round 2): a route endpoint
names a local topic, so the role check AND the edge builder both
read the typed rows carrying that topic identity — a literal end
on the same wire is a different endpoint and satisfies neither —
while fleet claims that deliberately quantify over wire subjects
keep the wire-grain accessor. The component's POSITIVE
completeness account is honored WITH THE POLARITY OF THE LAW
(rounds 5–6). `forbid_reaches` / `only_edges` certify an absence,
so incomplete knowledge in an involved component prevents the
proof: `holds` becomes `uncertified`, naming the instances and
their withdrawn capability flags, scoped by the
unreachable-unknown rule. The endpoint and count forms handle
completeness INSIDE their evaluators: a known, routed `require_*`
witness is a positive fact no incomplete set can erase, and a
route-backed structural failure is definite (the fleet's route
table is complete). Counts follow the canonical monotone rule
over a [known, known+hidden] interval — known endpoint rows are
the lower bound; an uncounted component that withdraws the
RELEVANT completeness (publisher counts consult publish +
cardinality, subscriber counts subscribe + cardinality) raises
only the upper bound; `min` holds once the lower bound reaches
it, `max`/`eq` definitely violate once the lower bound exceeds
them, and the undecided interval is `uncertified` — with the
eq/min/max conjunction judged over that interval. The claim row
is serialized AFTER this final verdict. Track A is capped at the
current schema exactly: the canonical layout table is versioned
by it. And the declared identity is
VERIFIED: both Track A and fleet recompute `shape_hash` from the
raw model half before any decoding (`verify_shape_hash`) — a
consistent hashed+unhashed endpoint edit under a stale shape_hash
refuses, so the identity that replay and composition compare is
always the identity of the bytes present. The typed decode is
STRICT and fallible (round 3): a malformed semantic row — a call
endpoint that is not a string, a non-string unknown reason — is
REFUSED, never filtered, because a silently dropped edge or hole
reason is precisely the omission the shared traversal must never
see; only genuinely optional facts (provenance, unplaceable decl
sources, a bus-free program's absent endpoint section) may be
absent. The top-level LAYOUT is canonical and closed (round 5):
order is not JSON pedantry here — it DEFINES the verified hash
ranges (`shape_hash` covers the bytes between its entry and
`sources`; `artifact_digest` covers everything before itself), so
known keys must appear in the emitter's canonical sequence,
unknown top-level keys are refused, and `artifact_digest` must be
the FINAL entry — a model-half section cannot be moved outside
the identity's coverage, and no tail entry can escape the
document digest. And every consumed document must carry ONE
unambiguous value per key, judged the way a parser judges it
(round 4):
duplicate object keys are rejected before parsing on their
DECODED names (`"shape\u005fhash"` and `"shape_hash"` are one
key), and the identity fields are located STRUCTURALLY — one raw
walk (`scan_top_level`) yields the top-level entries, and both
`verify_shape_hash` and `verify_artifact_digest` read exactly the
top-level field the parsed document consumes, so a nested decoy
in some other section is data, never the verified value.

Route derivation reads **roles**, not just topic identity. A
publisher end is an instance whose artifact has a send site on the
subject's topic, a subscriber end one that subscribes it — declaring a
topic is not using it, and any component importing a topic module
declares every topic in it. So no route can name a producer that does
not exist and satisfy a law about the consumer side with nothing
feeding it: a binding no instance publishes wires nothing, and is
refused before any claim is evaluated rather than reported as a law
failure.

**Uncertainty propagates.** A component's `unknowns` are part of the
composed model, not a footnote beside it. A prohibition whose source
can reach a vertex with an incomplete outgoing edge set answers
`uncertified` — that vertex's missing edges could lead to the target,
so the absence is not proved. `uncertified` fails like `violated`;
the distinction is recorded because the repair differs (resolve the
unknown edge, versus fix the program). Two rules keep it usable: a
concrete counterexample wins over a hole, and only a hole the claim's
source can actually reach counts, so an unrelated unknown elsewhere
in the deployment does not poison every law. `uninhabited_interface_call`
is not such a hole — in a closed world an interface with no
conformers has no values, so the site is dead rather than unknown.

Endpoints resolve through each component's `topics` table by wire
subject, never by local name.

A violation renders a **cross-artifact witness**: the instance-
qualified vertices, the route carrying **each** hop, and the source
file each vertex lives in — which is what Phase 0's source maps exist
to make renderable.

```
fleet claim `orders_pass_oms` violated — witness:
  prober-0::Probe::submit  [rogue/main.hl]
  -(route `bypass`)->
  gw-0::Gateway::on_order  [gw/main.hl]
```

### A signed fleet (GH #408 Phase 7)

A composition proves a world against the rows and artifacts it reads;
a signature proves those rows are the ones a key-holder meant. It
certifies **provenance and integrity, never behavior** — the rows never
claim a message will arrive, and a signature never claims the code is
good. Out of scope, deliberately: a compromised builder, a malicious
compiler, runtime memory tampering.

Two schemes, each one `std::crypto` also speaks, so a Hale program — a
supervisor, a deploy gate — verifies the same signature with the
language's own stdlib:

- **ML-DSA-65** (FIPS 204, pure, hedged), the default for a new key. A
  signature is `ML-DSA.Sign` under the § 5.2 context string
  **`hale fleet v1`** (13 bytes, ASCII), 3309 bytes. A Hale verifier
  calls `std::crypto::mldsa::verify(ParamSet::D65, pk, rows,
  std::bytes::from_string("hale fleet v1"), sig)` with the raw
  1952-byte key. The CLI compiles the same vendored PQClean sources
  the runtime links for `std::crypto::mldsa`
  (spec/crypto.md § ML-DSA), not OpenSSL's.
- **ES256** (ECDSA P-256 over SHA-256), OpenSSL's: raw `r‖s` 64-byte
  signatures, `std::crypto::ecdsa_p256_verify`. Existing keys and
  signatures keep verifying; `hale fleet keygen --alg es256` still
  makes one.

A signature covers the fleet's `deployment` rows: the **exact bytes**
`hale fleet export <seed>` writes — each instance's seed, host and
component shape hash, the derived routes, the claims. That is sound
because the rows re-derive byte for byte from the same source, and a
component whose model changes moves its shape hash. Nothing signs a
digest. The signature lives beside the fleet seed's source, in
`fleet.sig`, one line: `mldsa65:<6618 hex>` or `es256:<128 hex>`. The
prefix names the algorithm, and a signature is checked only against
the trusted keys of its own algorithm: an `mldsa65:` signature is
never tried against an EC key, nor an `es256:` one against an ML-DSA
key, and a trust set with no key of the signature's algorithm refuses
it as such. An unknown prefix is a refusal, not a skip.

Key files are the standard encodings, so other tools (OpenSSL 3.5 and
later among them) read them:

| Key | File | Encoding |
|---|---|---|
| ML-DSA-65 private | `<prefix>.pem`, 0600 | PKCS#8 `PRIVATE KEY` PEM, algorithm `id-ml-dsa-65` (2.16.840.1.101.3.4.3.18, no parameters), the private key the 32-byte seed ξ in RFC 9881's `seed` form (`[0]`); the only ML-DSA private form `sign` reads |
| ML-DSA-65 public | `<prefix>.pub.pem` | SPKI `PUBLIC KEY` PEM, the same algorithm, the 1952-byte key as the BIT STRING |
| ES256 private | `<prefix>.pem`, 0600 | PKCS#8 (or SEC1) PEM, P-256 |
| ES256 public | `<prefix>.pub.pem` | SPKI PEM |

`sign` takes its algorithm from the key file; `--trust` takes either
kind of public key, and one trust set may hold both. A key's id is the
first 8 bytes of SHA-256 over its SPKI DER, hex, for either kind.

```sh
hale fleet keygen ops                     # ops.pem (0600) + ops.pub.pem, ML-DSA-65
hale fleet keygen legacy --alg es256      # an ES256 pair
hale fleet sign fleets/prod --key ops.pem # fleets/prod/fleet.sig
hale fleet check fleets/prod --trust ops.pub.pem
```

**Trust is strict when declared.** Passing `--trust` (repeatable),
or declaring keys in the manifest, makes unsigned or unverifiable rows
a composition **error**:

```toml
[fleet_trust]
keys = ["keys/ops.pub.pem"]    # SPKI PEM, manifest-relative
```

There is no `require = true` knob, for the reason `no_base` exists in
`[claims]`: a trust set that quietly admits unsigned rows is law that
looks bound and binds nothing. An absent section means signatures are
not checked. The signature is verified before anything is composed,
over the rows just derived. The all-fleets form (`hale fleet check`
with no seed) takes trust from the manifest only; `--trust` there is an
error, so one flag cannot quietly rebind every declared deployment.

The fleet artifact records what admitted each component — unhashed
provenance, like the rest of the `components` section:

```json
{"id": "app-0", "artifact": ".hale/fleet/fleets/prod/app.topology.json",
 "sha256": "59ad65d4…", "signed_by": "a88ca61a96ffa055"}
```

`sha256` is the admitted artifact's bytes; `signed_by` is the rows'
key (first 8 bytes of SHA-256 over the SPKI DER) or `null` when trust
was not declared — a fact, not an omission, so a reader can tell
"unsigned admission" from "verified under this key". A fleet seed
names no binaries, so there is no binary attestation: whether a
running process is the binary its seed builds is runtime territory
(sent/delivered observation), and the rows never claim otherwise.

## Release signatures

A Hale release is signed — every one made once the release key exists
(`release/pubkey` committed) — so what installs a toolchain checks it
came from the release key before anything is unpacked. Like a fleet
signature it certifies **provenance and integrity, never behavior**.

- **Scheme.** ML-DSA-65 (FIPS 204), pure, hedged, under the context
  string `hale release v1` — the vendored PQClean implementation the
  runtime's `std::crypto::mldsa` links, so a Hale program verifies a
  release signature with `std::crypto::mldsa::verify(std::crypto::mldsa::ParamSet::D65, pk,
  bytes, std::bytes::from_string("hale release v1"), sig)`.
- **What is signed.** Every asset's **exact bytes**: each toolchain
  archive `hale-<tag>-<target>.tar.gz`, each `.sha256` file, each
  `hale-verify-<target>` and its `.sha256`, and the published image's
  manifest-list digest as the file `hale-<tag>-image.digest` (the bytes
  `sha256:<hex>`, no newline, as the registry reports it for the tag).
  A nightly's assets the same way.
- **Signature file.** `<asset>.sig` beside the asset, one line,
  `mldsa65:<6618 hex>` (the 3309-byte signature) and a newline; any other
  prefix is a refusal.
- **Keys.** The public key is `release/pubkey` in the repository, an SPKI
  PEM (`id-ml-dsa-65`, the 1952-byte key), shipped with every release as
  `hale-release-pubkey.pem` and served at
  `https://hale-lang.org/release/pubkey`. The private key is a PKCS#8 PEM
  in RFC 9881's seed form (the format `hale fleet keygen` writes), held
  only in the repository secret `RELEASE_MLDSA65_KEY`. A key id is the
  first 8 bytes of SHA-256 over the SPKI DER, hex.
- **Signing.** CI signs (`scripts/release-sign.sh`): the release job of
  `release.yml` and the publish job of `nightly.yml` sign every asset;
  the image build stages the manifest list under a tag of its run's own,
  signs that digest, and only then puts exactly that list under the
  public tags (`scripts/image-publish.sh`), so a signing failure moves no
  public tag. Before `release/pubkey`
  exists nothing is signed, with a notice; once it does, a tag or a
  nightly whose run lacks the secret fails before anything is published,
  and a secret that is not `release/pubkey`'s key fails the same way.
- **Verifying.** `hale-verify <pubkey> <file> <sig>` (crates/hale-verify,
  a static binary each release ships per target) exits 0 with one line
  when the signature holds; 1 when it does not; 2 on usage; 3 when a
  file cannot be read; 4 when the key or the signature is not the
  format's. The toolchain links the same verifier: a `hale` built with
  `release/pubkey` present carries the key, and the hosted toolchain
  download (`spec/habitat.md`, Its toolchain) and the published-image
  pull check against it (the image's digest before any of it runs, then
  run and tagged by that digest), refusing an unverifiable or unsigned release; a
  `hale` built before the key existed carries none and checks sha256
  alone, saying so. `install.sh` carries the key and the sha256 of each
  target's `hale-verify` from one release it names, holds the downloaded
  verifier to that sha256, and checks the archive's `.sig` with it.
- **Releases before signing.** They carry no `.sig`. A checker that
  holds the key refuses them unless `HALE_ALLOW_UNSIGNED_TOOLCHAIN=1`,
  when it installs against the sha256 alone and says so; a `.sig` that is
  there and does not verify is refused whatever that says.

## Secrets — confine, classify, claim (GH #436)

Hale's answer to secrets is not an analysis. It is the ownership
primitive doing its job, plus one classified operation, plus law.

**1. `@sealed locus L` — confinement.** A sealed locus's `params` are
readable only from inside its own methods. Others may still CALL it;
they may not read its state:

```hale
@sealed locus Signer {
    params { key: Bytes; }
    @effects(is: { secret_use })
    fn sign(m: Bytes) -> Signature { … }
}
```

This exists because loci are otherwise **not** field-encapsulated —
`self.child.key` typechecks from anywhere holding the locus, so
without sealing "the key never leaves the locus that owns it" is a
property you check rather than one that is true. The annotation is
opt-in and breaks no existing program. There is currently **no**
claim form for requiring an annotation, so a constitution cannot yet
demand `@sealed` across a group — a `require sealed(all G)` form is
the obvious follow-up, and the same gap applies to `@supervised`.

Only `params` are confined. Capacity slots and methods are untouched
— sealing confines state, it does not make a locus uncallable, which
is the entire point.

**`@sealed` and `contract { expose … }` cannot be combined.** They are
contradictory claims about the same boundary and sealing wins, so an
`expose` on a sealed locus reads as a permission it cannot grant — the
contract consistency check passes, a matching `consume` binds, and
every use of the field is then rejected. The pair is a check error.

`expose` cannot serve as the sealed allowlist without redefining it:
it is the coordinator/coordinatee surface, so honouring it would grant
reads to an `accept`ing parent while still denying them to a parent
holding the same child as a param — one field, public to one kind of
holder and not the other.

Param **initialization** is deliberately not restricted. A parent
writing `Signer { key: … }` already holds the value it passes, so
sealing the initializer would cost ordinary configuration and buy
nothing. Real secret material should be loaded inside `birth` from a
vault, environment, or file rather than passed in.

A constitution can then demand confinement rather than trusting that
every author remembered:

```hale
constitution SecretBaseline {
    vault_confined: require sealed(all vaults);
    no_plugin_secrets: forbid reaches(plugins, effects(secret_use));
}
```

**2. One classified operation.** The privileged method carries a user
effect class, so every path that can touch the secret is visible on
the call graph — `frontier::infer_effects` propagates it transitively
with no further annotation.

**3. Law.** The domain states who may reach it and how often, using
claim forms that already exist:

`secret_use` is a **compiler built-in** — the stdlib owns the
mechanism, the compiler owns the class identity, the application
states the law. Declaring `effect secret_use;` is an error: user
classes intern per-`Program`, so a stdlib-declared class had no
identity an application's claims could name, and the law over
`std::secret` was silently unenforceable and order-dependent.

```hale
claims {
    no_plugin_secrets: forbid reaches(plugins, effects(secret_use));
    one_op_per_request: bound secret_use <= 1 on paths from handlers;
}
```

A violation names the crossing call:

```text
claim `no_plugin_secrets` violated: `plugins` reaches
  `effects(secret_use)` — witness: `PluginHost::sneaky` -> `Signer::sign`
```

**`std::secret` closes the initialization gap.** Sealing protects the
read side; a parent writing `Signer { key: … }` still holds what it
passes. The stdlib loci therefore take the **name of a source**, never
the bytes:

```hale
locus Gateway {
    params {
        s: std::secret::Signer =
            std::secret::Signer { env_var: "SIGNING_KEY" };
    }
    fn go(m: Bytes) -> Bytes { return self.s.sign(m); }
}
```

`self.s.key` from `Gateway` is a compile error. The key is read during
`birth`, so it exists only inside a sealed locus from the moment it
enters the program and there is no construction site at which the
caller held it. `std::secret::Credential` is the same discipline for a
token or password, with a `fingerprint()` that is safe to log.

Sealing keys off the receiver's resolved type. Since GH #470 every
qualified path naming a Hale-source stdlib declaration resolves to
the mangled name that source declares — the whole surface, not only
sealed loci — so field-existence, method arity, and
interface-satisfaction checking apply to stdlib-typed values exactly
as to user types (the old `Ty::Unknown` tolerance was fail-open:
a wrong-arity method coerced to a stdlib interface unchecked and
corrupted memory at the fat-pointer call). Rust-implemented builtin
handles keep the permissive typing; their path-call names are
validated by the stdlib surface registry.

**The recommended shape**, a pattern rather than an enforced contract:
an ordinary function prepares a request from public data and returns a
closed plan; the sealed locus interprets the plan and performs the one
privileged step. The planner never receives the secret, a handle, or
any secret capability. Prefer a closed operation enum over a callback
— a finite vocabulary is reviewable, a function parameter is a
programmable oracle. Worked end to end in
`crates/hale-codegen/tests/fixtures/examples/secrets-sealed-handler.hl`.

**In the artifact.** `sealed` is a hashed model row (schema 1.9), so a
locus gaining or losing `@sealed` moves `shape_hash` and a
`--check-topology` gate sees it. Confinement is a structural property
rather than only a claim input: a seal changing with no topology diff
would be exactly the invisible security change the artifact exists to
surface.

`require sealed` replays from that row. `require attributed` does not:
it turns on DIRECT effect sites, and the artifact exports inferred
per-fn effect sets rather than the direct/transitive distinction, so
that form is **compiler-certified** — the artifact carries its verdict
and not the facts to recompute it.

### What this guarantees, and what it does not

> The secret lives in a locus that owns it, the domain cannot obtain
> it, the only operations on it are classified, and the domain's
> claims constrain who may reach those operations and how often.

This is confinement, and **not** noninterference. Explicit information
flow is a claim of its own: `forbid flows(Credential, args(std::log::*))`
(F.69, GH #2226, § Claims) holds when no value data-dependent on a
credential — assignment, field read, string building, a call's return of a
dependent argument — is passed to a logger, and fails closed on a value
kept in locus state or published on the bus. What stays out of scope is
the stronger property: control dependence and timing, which only a
comparison of executions sees. Two residual assumptions, both
deliberate:

1. **The sealed locus's own body is trusted.** Sealing stops others
   reading the field; it does not stop the owner returning it. Keep
   that locus small enough to review.
2. **Primitive classifications are compiler-asserted facts.** That
   `crypto::hmac` behaves as claimed is a declaration in the stdlib
   frontier, not a proof — the same trust every effect claim rests on.

Deliberately out of scope, each a separate and stronger theorem:
derivation tracking through a sealed locus's own operations (the MAC
`sign` returns is derived from the key and is a value of no
`Credential`), control dependence (a constant-time compare still lets the
*verdict* be published), resource uniqueness (nonce counters, DRBG
state), and zeroization.

## The requirements artifact (GH #1835)

Beside the topology artifact, which states what a program **is** (the
model and its law), the checker emits the **requirements artifact**:
what the program **needs** from whatever environment runs it, derived
from its code. An environment (a habitat, a compose file, a test
harness) reads it and binds each need; the hand-written sections of a
manifest that say the same thing are compared with it and, in time,
replaced by it. It is built in slices, one kind of need at a time;
**slice 1 states secrets**, and it is the only kind this version emits.

`hale check <t> --dump-requirements` prints it (stdout when bare,
`--dump-requirements=<path>` writes the file; a following argument is
never taken as the path, as with `--dump-topology`). Like the topology
artifact it is refused, exit 1, for a program that does not typecheck,
and it changes nothing the check reports or its exit status. It is
per-evaluation: `--workspace` and `--matrix` refuse it.

```json
{
  "schema": "hale.requirements",
  "version": "1.0",
  "program": "api",
  "secrets": [
    {
      "name": "operator-token",
      "source": "declared",
      "variable": "HALE_SECRET_OPERATOR_TOKEN",
      "kind": "credential",
      "family": false,
      "readers": ["api"],
      "reads": [
        { "file": "main.hl", "line": 13, "col": 46, "kind": "credential" }
      ]
    },
    {
      "name": "SIGNING_KEY",
      "source": "env",
      "kind": "signer",
      "family": false,
      "readers": ["api"],
      "reads": [
        { "file": "main.hl", "line": 15, "col": 61, "kind": "signer" }
      ]
    }
  ],
  "unnamed": [
    { "file": "main.hl", "line": 32, "col": 42, "kind": "credential", "field": "vault" }
  ]
}
```

- **`schema`, `version`.** `hale.requirements` and a `major.minor`
  version, `1.0` here. A minor version adds keys or values a reader may
  ignore; a major version changes what an existing key means, and a
  reader refuses a major it does not know. The topology artifact's
  `schema` is versioned the same way.
- **`program`.** The checked program, by its directory's name: the name
  a manifest's `readers` give it (spec/dna.md § Declared secrets).
- **`secrets`.** Every secret the program reads, one entry per `source`
  and `name`, sorted by source (`declared`, `vault`, `env`, `file`) and
  then by name. A secret is **read** where the code names it:
  - `declared`: a read of `HALE_SECRET_<NAME>` (or a family's
    `HALE_SECRET_<NAME>_FAMILY`), the variable a declared secret's
    readers are handed its vault entry in, through `std::env::var` or
    `std::env::var_exists` with the variable written as a string literal
    or a const of one, or as `env_var:` of a `std::secret` locus. `name`
    is the secret's (`HALE_SECRET_OPERATOR_TOKEN` is `operator-token`)
    and `variable` the one read; `family` is true when the family's
    prefix variable was read;
  - `vault`, `env`, `file`: a `std::secret::Credential` or
    `std::secret::Signer` literal whose `vault:`, `env_var:` or (a
    `Signer`'s) `key_file:` is a string literal or a const of one, `name`
    being that string. An empty one names no source and is no read.
- **`kind`.** How it is read: `credential` or `signer` when a
  `std::secret` locus presents it (its source reads the variable, or
  names the entry), `entry` when the program reads only the entry's name
  and carries it on to code the checker does not follow to a locus. A
  secret's `kind` is the strongest of its reads' (`credential`, then
  `signer`, then `entry`); each read carries its own.
- **`readers`.** Who reads it, as a manifest's `readers` name them: the
  checked program by its directory's name, or `host.<command>` when a
  host command runs it (§ "Drift against `[dna.secrets]`" below). A
  declared secret lists the names its declaration gives the program, when
  it gives any, and otherwise the one it should: the host command's, else
  the directory's. A secret of any other source, which no declaration
  narrows, lists all of the program's names. An environment that runs
  several programs reads each one's artifact and joins them by `source`
  and `name`.
- **`reads`.** Each read's place, its file relative to the program's
  directory, sorted.
- **`unnamed`.** A `std::secret` literal whose source is computed
  (`vault: self.vault`, `vault: dna::nerves_vault_name(org, "owner")`):
  a secret the program reads whose name the checker cannot see. It is
  listed, never left out, so a reader of the artifact knows the list of
  names is not the whole of what the program reads.

The walk covers every expression the program holds (a body, a param
default, a const, a field default) in the program's own seeds and the
seeds it imports. What the code cannot say yet is the manifest's alone:
whether the value is drawn by the habitat or filled by a person
(`kind = "drawn"` / `"slot"`), and who may read it (`person`). The next
slice makes a secret a parameter of the main locus typed by that kind,
and its reads those parameters.

### Drift against `[dna.secrets]`

A program whose directory has, at or above it (no higher than the
repository's root, the directory holding `.git`), a `hale.toml` with a
`[dna]` table is part of the organism that manifest declares, and every
`hale check` and `hale verify` of it compares its `declared` reads with
the manifest's `[dna.secrets]` (spec/dna.md § Declared secrets). The
search passes over a `hale.toml` without `[dna]` in the program's own
directory (the program's manifest, for its `[deps]`) and stops at one in a
directory between the program's and the organism's: that is a project of
its own nested in the repository, whose programs are none of the
organism's by their directories, even where one shares a reader's
directory name. A host command of the organism that runs such a program
(below) still makes it the organism's, under `host.<command>` alone. Each
difference is a **warning** in this version, refused in a later one:

| difference | where it is reported |
|---|---|
| a secret read in code that the manifest does not declare | at the first read, naming the secret, its variable and the manifest |
| a secret read by a program its declaration's `readers` do not name | at the first read, naming the declaration's table and line |
| a family's prefix read for a secret that is no family | at the first read |
| a secret whose `readers` name the program, that the program never reads | at the manifest's `[dna.secrets.<name>]` line (`hale.toml:<line>:1`) |

A program goes by every name a manifest's `readers` may give it: its
directory's, and `host.<command>` for each `[dna.host.<command>]` that
runs it. A host command runs the program whose directory one of its
`install` or `uninstall` words names, relative to the manifest's
directory (where the habitat runs it): the directory itself (`hale run
node …`) or a file directly in it (`sh node/install.sh …`). A read agrees
with a declaration naming any of the program's names, and the warning
for one naming none of them names them all, the host command's first. A
host command none of whose words names a directory holding a `.hl` file,
or a file directly in one, runs a program the checker cannot tell: a read
whose `readers` name such a command is not compared, rather than
demanding a reader that would hand the secret to the wrong program.

The last is reported only when the check loaded the whole program (a
seed directory, or a file with no other non-test `.hl` file beside it),
so a file checked alone never reports its siblings' reads missing, and
only for a declaration naming the program by its directory: a host
command's script may read a secret itself. A test program (`*_test.hl`)
is never compared, and a secret no program reads (a person's alone, or a
host command's, `host.<command>`) is not the program's to read. A declaration the toolchain refuses is one
warning at the manifest, and nothing is compared. `--json` carries a
warning at the manifest as a record of its own whose `file` is the
manifest. `hale verify` fails on these as on any advisory.

## Structural & design rules

| Check | Catches | Severity | Enforced by |
|---|---|---|---|
| **CQRS / no-locus-return** | a locus `fn` member whose return type (or `fallible(T)` payload) names a user-declared locus type — returning a managed entity from a method is a Law-of-Demeter / CQRS / Dependency-Inversion violation that also leaks via payload-arena routing | error | `check_no_locus_return` |
| **Stdlib error-type shadow** | a user-declared `type IoError` / `ParseError` / `CryptoError` / `IndexError` / `KeyError` / `EmptyError` whose shape doesn't match the stdlib's, when that error type is reached by a fallible stdlib call: the error a call fails with is its stdlib surface row's (`std::time::parse_iso8601` reaches `ParseError`, `std::compress::gzip` `IoError`), or, for a path that renames to a Hale-source stdlib fn, that fn's `fallible(E)` | error | `check_stdlib_error_shadowing` (resolve) |
| **Codec purity** | a bus codec whose `encode` / `decode` method isn't pure (codecs may be dispatched off-thread): it writes a `self` field, publishes, violates a closure, prints, or calls a stdlib function whose row in the stdlib surface table carries `syscall`, `block` or `publish`, or a fn that does any of these | error | `check_main_and_bindings`, reading the purity column of the effect rows, whose stdlib leaves are derived from the surface table |
| **`ring_layout` contract** | a foreign-ring layout declaration that's internally ill-formed — unknown scalar/`len_prefix` repr, missing `framing` (or `byte_records` without a `len_prefix` / `buffer_size`, or `slots` without `slot_size` / `slot_count`), no cursor / a cursor without an `at`, unknown cursor ordering or unit, a missing `magic` / `data_at`, or a `shm_ring(..., layout: N)` whose `N` doesn't resolve to a declared `ring_layout` | error | `check_ring_layout` + `check_main_and_bindings` |
| **`ring_layout` geometry** | a *cross-field* inconsistency that would let a record header land out of bounds or silently corrupt the reader: a header scalar or the cursor overrunning `data_at`, two fields overlapping, a non-power-of-two `align`, a `pad_sentinel` too wide for the `len_prefix`, a `len_prefix` width `> align`, a non-8-aligned `atomic_u64` cursor, or (producer side) a `buffer_size:` that isn't a multiple of `align` | error | `check_ring_layout` + `check_main_and_bindings` |
| **Foreign-ring payload shape** | a `layout:`-bound topic whose payload is neither flat-shapeable (typed mode — read by direct cast, needs a fixed byte layout) nor `BytesView` (raw-frame mode — a bounded view per record, for heterogeneous rings); e.g. a struct with `String` / `Bytes` / variable-size fields. Enforced regardless of `where zero_copy` | error | `check_main_and_bindings` |
| **A value-returning violator is fallible** | a value-returning fn or locus method that may violate (a `violate` statement in its own body, or a call to a value-returning fn that may violate and is not `fallible`; a call to a method returning nothing does not count) and is not declared `fallible(ClosureViolation)`: "\`P.take\` returns a value and may violate (\`violate exhausted\`): declare it \`fallible(ClosureViolation)\`; its callers then say what happens when the locus fails", the parenthesis "through \`helper\`" for a call, the notes at the call and the `violate`. Lifecycle bodies, bus handlers and `fn main` are exempt (`spec/semantics.md` § "A value-returning method that may violate is fallible") | error | `violate_fallible_laws` |
| **One error type for a violator** | a fn that may violate declared `fallible(E)` with `E` other than `ClosureViolation`: "\`P.take\` may violate (\`violate exhausted\`) and is declared \`fallible(E)\`: a fn that may violate is \`fallible(ClosureViolation)\`, and a fn has one error type" | error | `violate_fallible_laws` |
| **Violation in a method returning nothing** | a fn returning nothing that may violate and is not `fallible`, with the same exemptions: "\`P.poke\` may violate (\`violate exhausted\`): declare it \`fallible(ClosureViolation)\`; its callers then say what happens when the locus fails. This becomes a law in a later release" | warning | `violate_fallible_laws` |
| **A bare enum word rendered as text** | `println`, `print`, `to_string`, `String + x` or an f-string hole rendering a value of a non-generic program enum that has a payload-free variant with no `@display` and no `@wire_case` on the enum: "this renders a \`Mode\` as text, and its variant \`Goal\` has no text of its own, so it prints \`Mode::Goal\`: …", naming `Mode::name(x)`, `@wire_case(...)` and `@display("…")`. `{x:?}` is not advised on (`spec/semantics.md` § Rendering values as text, GH #2450) | warning | `advise_bare_enum_text` |
| **Cell slot-of-origin** | releasing a `Cell<T>` into a different `(locus, slot)` than it was acquired from | error | codegen |
| **Recovery event alphabet** | a name in a closure's `persists_through(...)` or `resets_on(...)` that is not a recovery event: the alphabet is closed, `restart`, `restart_in_place` and `quarantine`; the message names it at the name, and suggests the event a misspelling one edit away means | error | `outside_the_alphabet` (closure events) |
| **Persisting through dissolve** | `dissolve` in a closure's `persists_through(...)`: an accumulator does not outlive its locus's dissolve, so the clause can mean nothing | error | `persists_through_dissolve` (closure events) |
| **Contradicting recovery clauses** | a recovery event one closure names in both `persists_through(...)` and `resets_on(...)`: the two contradict each other. Reported at the `resets_on` name, with the `persists_through` name as its witness | error | `in_both_clauses` (closure events) |
| **Unreached recovery event** | in a closed world (the program has an entry: a `main locus` or a `fn main`), a recovery event a closure of the program's own seed names that no handler and no recovery statement applies to its locus, read from the handler rows and from the recovery statements outside the handlers as the checker types them, each on the locus its receiver's type names, a generic body's per specialization (a spent `restart(c) for N` bound is `quarantine`). The witness is each handler and statement that names the locus, with the events it applies, or the locus when none does. Not judged for an imported locus, nor for an event some recovery applies to a child no row names (a generic supervisor's handler's type parameter, or a receiver of a type parameter in a generic body no specialization binds) | warning | `unreached_events` (closure events) |
| **Persistence with no accumulator** | `persists_through(...)` on a closure whose assertion has no `sum`, `count` or `mean`: there is nothing to keep. Reported at the clause, with the assertion as its witness | warning | `nothing_to_keep` (closure events) |
| **Sealed confinement** | a read or a write of a `@sealed` locus's `params` field from outside that locus's own members (`self.signer.key` in its parent), naming the methods to call instead; see § "Secrets — confine, classify, claim". Judged over the param-access rows the checker records for every access through a locus-typed receiver, sealed or not, which the `--sealable` survey reads too. A parameter's default is judged where it is evaluated, at each call that leaves it, with that caller as the reader, and refused once, at the default. A receiver typed as a generic locus's specialization (`b: Box<Int>`) reaches the generic locus's `params`, and is judged against its `@sealed`. A generic body is judged in each of its specializations, so an access through a value of a parameter type (`self.inner.key`, `inner: T`) is refused where it is written when a specialization binds that type to a sealed locus, once however many do, through a chain of fields of any depth (`self.h.s.key`, `h: Holder<T>`) | error | `outside_access` (sealed access) |
| **Cross-pool spawn as a value** | a locus literal used as a value (let-bound, an argument, a field, a sub-expression) where the ownership graph's bubble plan posts it to an owner on another thread: a cross-pool spawn is fire-and-forget (`spec/semantics.md` § "accept bubbling"), so it may only be a bare statement. A member body's literal whose enclosing locus runs both on the owner's thread and off it (a `Mixed` edge: a same-tower birth in some instances, a post in others) is refused the same way, naming the instances and their threads. Judged at every place lowering builds the literal, a default's expansions included, from the ownership graph's sites and expansions and the typed bodies' omitted arguments | error | `cross_pool_spawn_used_as_a_value` (lowering laws) |
| **Cross-pool child shape** | a locus the ownership graph's bubble plan posts to an owner on another thread is born there from a marshaled copy of its params (`spec/semantics.md` § "accept bubbling"), so each param is a type the spawn marshals (a scalar of `Int`, `Float`, `Bool`, `Decimal`, `Duration`, `Time`; a `String`; a `Bytes`; a struct whose fields the bus carries; a fixed array of those) and the child keeps no work the far side would schedule (a non-empty `run()`, bus subscriptions, closures, capacity slots, an `accept`). Judged once per child, at the first literal that crosses (GH #1942: the build refused both, after a passing check) | error | `cross_pool_child_shape` (lowering laws) |
| **Self-containing locus** | a locus whose params defaults construct one of its own kind by value, by a literal or through a fresh-factory call, so its construction has no floor (`spec/types.md` § "A locus may not contain itself by value"). Reported at the param that closes the cycle, naming the ring | error | `self_containing_locus` (lowering laws) |
| **Self-containing record** | a record type that holds a value of its own kind, directly or around a ring of records, through a field, a tuple's part or a fixed array's element (a generic record's fields with its arguments substituted, an alias's target), so no value of it can be built (`spec/types.md` § "A record may not contain itself by value"). A `bounded[T; N]` of the record, or an enum holding it, is no such edge. Reported at the field that closes the ring, naming each field on it | error | `self_containing_record` (lowering laws) |
| **Role declared once** | a `role` declared twice (`spec/types.md` § "Roles"): a role is one name the deployment maps, not a merge. Reported at the second declaration, with the first as its witness | error | `declared_twice` (roles) |
| **Declared role** | a role an `includes` names that no `role` declares (a row's `requires` is the surface laws') | error | `undeclared` (roles) |
| **Acyclic role includes** | a role reachable from its own `includes` chain: composition is grant-only and union-only, so a cycle says nothing | error | `role_cycle` (roles) |
| **Principal declared once** | a `principal` declared twice, or one named `program`, the program's own (§ The transition system): a principal is one name across the program's seeds. Reported at the second declaration, with the first as its witness | error | `principal_laws` (principals) |
| **Declared principal** | a principal a `holds` or a `@runs_under` names that no `principal` declares | error | `undeclared` (principals) |
| **Acyclic principal holds** | a principal reachable from its own `holds` chain: holding is grant-only, so a cycle says nothing | error | `principal_laws` (principals) |
| **Runs under a held principal** | a locus whose `@runs_under(P)` names a principal some principal its owner runs under does not hold (`holds` is transitive; the program's own principal holds every declared one). Reported at the principal's name | error | `principal_laws` (principals) |
| **Pool starvation** | two or more `run()` bodies that statically never return sharing one cooperative pool of the deployed root (the main locus's own `run()` counts on pool `main`): the pool runs each `run()` to completion in birth order, so the later ones never start (`spec/semantics.md` rules 7 and 8). Read from the placement table's rows and the flow rows' "never returns" column; not reported on a pool where the dead-receiver error fired | warning | `check_pool_starvation` |
| **Birth-order trap** | a params field of the deployed root whose `run()` runs inline on the main thread and statically never returns, with params declared after it, which are then never born. Reported once, at the first such field, listing the fields it starves; read from the placement table's rows and the flow rows | warning | `check_birth_order` |
| **Manual drain not honoured** | a loop that a locus whose `run()` reads `draining` runs — in that `run()`, or in a fn or method of the program it calls, transitively (a call on `self` or a bare call) — and that the analysis cannot see stop on the drain. Such a locus is manual: the runtime places no back-edge stops in its loops (`spec/semantics.md` § "Drain cascade (whole-process)", GH #1858), so each loop must stop on the flag or end on its own. Proven, and silent: a `for` (it ends with its collection); a `while` whose condition is `false` whenever the flag is up (`while !self.draining { … }`, `while open && !self.draining { … }`); a body that tests the flag on every iteration with the test leading out — a statement of the body's own, reached before anything that could `continue` past it, `if self.draining { …; break; }` (or `return`; the flag may be one `\|\|` operand) or `if !self.draining { … } else { break; }`; and a loop that can end without the drain — a condition that reads a local or a call, which the loop can change, or an exit (`break`, `return`, `fail`, `terminate`, `violate`, `or raise`, `or fail`) no test of `draining` guards. Reported, at the loop: the flag copied into a field and tested later (`if self.draining { self.stopping = true; }` … `while !self.stopping`), a test on only some paths (under another condition, or after a `continue`), an endless inner loop, a loop that waits on another locus. Waits need no rule: every blocking wait wakes on the drain. "this loop reads \`draining\` but I can't see it stop on it: locus \`W\`'s \`run()\` reads \`self.draining\`, so the runtime leaves its loops to it. Test it in the condition (…), or first in the body (…)", with the way `run()` reaches a callee's loop as its step. A loop of a locus that never reads `draining` in its `run()` (the runtime stops it), and a standard-library locus, are never reported. A warning, not an error: the author chose manual control and may have a reason, and the drain's grace is the runtime's backstop; `hale verify` fails on it, as on every finding. It replaced "Drain hook behind an endless run" (GH #1838), which the runtime's back-edge stops retired | warning | `check_drain_not_honoured` |
| **Dropped scope-local delivery** | a bus subscriber — or a locus that keeps one for its whole life: one its params defaults build, transitively, or its bodies build and `accept` or store in a field — built and dissolved inside one call (a `let` or a bare statement, neither stored in a field nor returned, with no `accept` owning it) whose enclosing scope runs on a classic cooperative pool (not `where async_io`; a free fn's domains are its callers'): its subscription registers with that pool, and the call holds the pool's worker for the subscriber's whole life, so a delivery to it waits for a park point of a `run()` on that worker (a sleep or a yield there delivers the pool's queued cells; one in a handler delivers nothing) and is dropped at its dissolve when none comes first (`spec/runtime.md` § "Subscriptions follow the tower"). The advisory does not look for the park point: it fires at every such literal. Reported at the literal, naming the locus, the call and the pool, and saying to place the pool `where async_io` or keep the subscriber beyond the call; a literal in a bus handler is type-check rule 20's, and a scope whose domains are unknown proves nothing. Read from the allocation summary's rows, the ownership graph and the placement table's dynamic sites | warning | `check_scope_local_subscriber_on_classic_pool` |
| **Subscriber torn down at its statement** | a bus subscriber — or a locus that keeps one for its whole life (as the row above) — built by a literal in statement position (a bare statement; a let-bound one lives for its scope and hears across a park point there, and the row above judges it on a classic pool), whose locus writes neither `birth()` nor `run()`, with no `accept` of its type owning it: it is a transient throwaway (`spec/semantics.md` § "Locus instantiation") born and torn down inside the statement, its subscription with it, so a delivery can never reach it, and with no hook of its own the build was for the hearing alone; the program is silent by design and the author meant otherwise. A statement-position locus with a `run()` runs it and hears while it runs, and one with a `birth()` does its work there (a fire-and-forget literal, `spec/styleguide.md`), so neither is reported; nor is a holder with neither whose params field holds a child that has a `run()` (transitively: the statement lives while that child's `run()` runs, and the subscriber the holder keeps hears meanwhile); nor the entry (`main locus`). Reported at the literal, in a `birth()` or another hook, a method or a free fn; not in a `run()` body, a nested block's included (the runtime keeps a statement literal there alive while the `run()` runs, so it hears), not in a bus handler's (type-check rule 20's) and not in `fn main`'s (its literal is the program's root); naming the locus and the call, and saying to `accept` it in the enclosing locus or hold it in a field. Read from the allocation summary's rows (and their entry kind), the ownership graph and the declarations (which locus wrote a `run()`, which params field holds a locus) | warning | `check_subscriber_torn_down_at_its_statement` |
| **Publish before its subscriber** | a send written, in one body, before a literal building a locus that subscribes to its subject — the literal's own locus, or a locus its params build (by their declared types), a `**` subscription covering the subject included, keyed or not — where the literal is a statement, a `let`'s value or an assignment's, and "before" is the order written (a send after the literal inside one loop is the next iteration's, which the built instance receives). A cell reaches the subscribers registered when it is published (`spec/runtime.md` § "Lifecycle obligations", line 6), so that subscriber never receives it. Reported at the send, the literal its witness, saying to build the subscriber first or publish once it exists. Read from the bundle's bodies, the scope and the bus graph. What a statically built tree publishes to itself while it is built is not this rule's (2026-10-12) | warning | `check_publish_before_subscriber` |
| **Hot-path allocation** | an allocation per loop iteration or per bus message in the program's own fns: a locus instantiated, a factory's result bound (the factory is the free fn the summary resolved the call to, by declaration: an imported seed's through its alias, never a stdlib call; until 2026-10-17 a path's last segment was matched against the tail of every imported fn's mangled name, so an imported `one_arg` returning a locus made each `std::env::arg(i)` a finding, downstream handoff), an allocating receive in a loop; under `@hot` also `snapshot()` / `finish()` and a whole-struct `self.<field> =` replace. Read from the allocation summary's rows; an error under `@hot`; elsewhere a warning only when asked for — `hale check --warn-hot-path` or `hale verify` (GH #1948, 2026-11-15) — that `@unbounded` or `@bounded_by(<name>)` silences | warning (opt-in) / error | `check_hot_path_alloc` |
| **Unit declared once** | a `unit` declared twice (`spec/units.md` § "Declarations"): a unit is one node of the catalogue. Reported at the second declaration's name, with the first as its witness; a unit of a name the stdlib's time catalogue declares (`ms`, U4) is that unit declared again, the message naming the catalogue | error | `declared_twice` (units) |
| **Declared unit** | an equation's target, a denomination or an origin that names no declared unit, at the name, suggesting the nearest declared one, a program's own before the stdlib's; a retired time unit (`m`) says what it is now instead (minutes are `min`) | error | `undeclared_units` (units) |
| **Unit cycles multiply to one** | a cycle of unit equations whose product is not one, at the equation the closure found inconsistent, stating what it claims and what the other equations imply; the witness is the other path, each step at its declaration | error | `inconsistent_cycles` (units) |
| **One quantity per component** | a second quantity declared with `quantity` and no policy over one component of the catalogue: the component's other types are denominations of its one quantity. Reported at the second's name, with the first as its witness; and a refinement of a quantity denominated in a unit outside its component | error | `second_quantity` (units) |
| **Quantity counts an Int** | a quantity over anything but an integer (`Int`, `U64`), a quantity with no `in`, and `Int in D` with no `quantity`, each saying what to write; and a quantity counting another integer than its component's quantity (an `Int` count and a `U64` count of one denomination never mix, GH #2131), at its base, naming the conversion through the count with the component's quantity its witness | error | `quantity_shape` (units) |
| **Point over a quantity** | a `point` over anything but a quantity, an `origin:` on anything but a point, and a point's denomination or origin in a unit outside its quantity's component | error | `point_shape` (units) |
| **Round and range clauses** | a `round:` naming none of `floor`, `ceil`, `trunc`, `half_even`, `half_up`, or on an identity or a range; a `range:` bound that is no integer literal, a range holding no value, a range holding values the integer it counts does not (a negative bound over a `U64`, GH #2131), and a refinement's range outside its parent's (with the parent's range as its witness) | error | `clauses` (units) |
| **Identity and range bases** | an identity that is not `distinct` over an integer (`Int`, `U64`) or has a denomination; a range type over a primitive that is no integer or with a denomination, and a refinement of an integer with no `range:` | error | `identity_and_range_bases` (units) |
| **Refinement of a scalar** | a scalar declaration over a name nothing declares; a refinement (no kind word) of a struct, an enum, an alias of one, a locus or another non-scalar; a refinement chain that comes back to itself | error | `refinement_bases` (units) |
| **Unit named like a literal suffix** | a `unit` named `d`, the Decimal literal's suffix (`3d` is the Decimal `3`), or `e` / `E` and a digit, a Float's exponent (`3e5`): the lexer reads either before a unit, so no literal could write the unit. Reported at the name | error | `literal_suffix_names` (units) |
| **Named like a builtin type** | a quantity, a point, an identity, a range or a `unit` of a program named like a builtin type: a primitive (`Bytes`, `Int`, `String`, …; a type position reads it before any declaration, so the declaration could never be named) or a builtin error type (`IoError`, `RangeError`, …). Reported at the name: "type \`Bytes\`: \`Bytes\` is the builtin buffer type; a quantity cannot take a builtin type's name" | error | `builtin_type_names` (units) |

CQRS is GitHub issue #18 item 6; its three sanctioned remedies
(parent-child + contract, bus mediator, delegation) are named in the
diagnostic. See `spec/semantics.md § Locus method dispatch`.

## Default-on & opt-in analyses

One GitHub issue #18 analysis runs **by default**: item 4 (bus-graph property
checks — *errors*, fail the build). The rest, including item 1 (memory-bound),
are **opt-in** (behind a flag) or deferred. Only item 4 is a build gate; don't
assume the others in a build:

- **Memory-bound proofs (item 1)** — **opt-in**, two ways. The proof is
  opt-in by design: "bounded per epoch" only means something for a
  long-lived process (a daemon, a bus handler, a persistent locus), so a
  script that allocates and exits owes it nothing and pays nothing by
  default — the same descent-curve stance as the `@locality` cache-tier
  budgets (annotation/flag-gated, never automatic). The two opt-in surfaces:
  - **`@bounded locus L { … }`** — the in-source opt-in. A locus annotated
    `@bounded` is checked on every `hale check` (no flag), and a
    `@unbounded fn`/`@unbounded run { … }` inside it is the greppable
    carve-out that silences one body's sites. This is the descent marker:
    the locus that took on long-lived state asks for the proof on itself.
    *(Currently advisory warnings; the intended end state is a hard
    **error** contract once the precision refinements — store-latest vs.
    append, `@form(cap)` composition — drive in-scope false positives to
    zero.)*
  - **`@bounded_by(<name>)`** (GH #1490) stands wherever `@unbounded`
    stands — a free fn, a locus method, a lifecycle hook — and
    silences exactly what it silences: the survey's sites in that body
    and the hot-path lint's warnings for it (one rule: both put the fn
    in the summary's silenced set). The two say different things.
    **`@unbounded` means the growth is not yet understood**;
    **`@bounded_by(<name>)` states the input that bounds it** — real
    growth, bounded by something outside the code: an in-memory mirror
    of the record (`@bounded_by(record)`), a queue of open requests
    (`@bounded_by(open_requests)`). The argument is one identifier or
    dotted name (`@bounded_by(self.fan)`), kept as written; it is
    documentation and is never resolved. A missing or empty argument,
    or more than one, is a parse error. A fn carries at most one of the
    two: `@bounded_by` beside `@unbounded` is refused at the
    `@bounded_by`, saying to keep it when the bound is known and
    `@unbounded` while it is not; a second `@bounded_by` is a duplicate
    (§ Decorator stacks), and on a hook both are refused where it
    parses. It meets `@unbounded`'s contradictions under its own
    spelling: with `@hot`, with an effect assertion that forbids
    `alloc`, and with `@budget(alloc_per_call = 0)`.
    `--dump-alloc-summary` shows the bound beside the fn
    (`bounded_by(record)`), and `--report-unbounded-use` reports it.
  - **The whole-program advisory survey — DEFAULT-ON since 2026-07-02**
    (the M3 stage-5 flip, after a full-corpus audit triaged all 402
    warnings: every true positive preserved, every residual false positive
    in a documented accepted class — see
    notes/unbounded-alloc-audit-2026-07-02.md). Flags every site
    regardless of `@bounded` (a `@unbounded` or `@bounded_by` fn is still suppressed, and
    so is a site with **no author position**: one whose span lies in
    source a desugar generated — at or beyond
    `API_SYNTH_BASE` (the window of source the serve expansion generates), or in a declaration the snapshot's origin rows
    mark synthesized whose offset no source file owns, a `json_gen`
    parser or api codec owning none — and no other site, whoever's
    code calls it; the check's warnings and the editor's
    `hale/allocSummary` decide with the same rule);
    run-to-exit programs (a `main` with no `run` loop and no bus handler
    of the program's own) warn nothing — a script owes the proof nothing.
    A `run` loop or bus handler counts only on a locus the program can
    start (GH #1490): every locus its own seed declares, and every
    imported or stdlib locus a path in a fn its `main` reaches (or in a
    started locus's declaration) names — a literal, a param field of its
    type, a binding's adapter. An imported seed's handlers run in the
    processes that start them, so a program that only calls a seed's
    fns runs to exit however many handlers the seed declares (the host's
    verb program over `dna/host` and `dna/core`). A call through a
    function value the walk cannot resolve leaves the set unknown, and
    every own `run` loop and handler counts, as before.
    The survey judges the program's own sites over the whole program:
    calls into imported seeds and into the stdlib's Hale-source bodies
    are followed, so a site reached unboundedly through them (a stdlib
    loop the program starts that dispatches to its handler through an
    interface) is reported; a stdlib body the program never reaches
    runs nothing: it invokes nothing, passes nothing to a parameter
    (a call it makes neither taints a method of the name nor any fn's
    parameters), seeds no long-lived frame and consumes no returned
    value. Warnings print but
    never fail the build. **`--no-warn-unbounded-alloc`** is the opt-out;
    `--warn-unbounded-alloc` is accepted-and-ignored (the former opt-in
    spelling).
    **`--report-unbounded-use`** says which `@unbounded` and
    `@bounded_by` decorators silence anything (GH #1490). It prints one
    line on stdout per decorated fn or lifecycle hook of the program,
    its imported seeds' included, and of the stdlib source it reaches:
    the appended api runtime's, and the analysis copy's fns and hooks
    the program reaches:
    `unbounded-use<TAB><path>:<line><TAB><fn><TAB><survey><TAB><hot-path><TAB><decorator>`.
    `<path>` is relative to the working directory (a stdlib decorator's
    is `crates/hale-stdlib/hl/<file>`, as the repository spells it,
    whatever the working directory), `<line>` is the
    decorator's (a hook takes no other decorator, so its declaration
    opens with it), and `<fn>` is spelled as the program spells it.
    `<survey>` counts the fn's sites this survey would report were the
    decorator removed: final verdict unbounded accumulation, the
    program's own, at an author position — the same filter as the
    warnings — and 0 in a run-to-exit program. `<hot-path>` counts the
    hot-path allocation warnings the lint drops for the fn (0 for a
    `@hot` fn, whose findings are errors either way). `<decorator>` is
    `unbounded`, or `bounded_by(<name>)` with the name as written. The carve-out
    drops a fn's own sites and findings and nothing else — no verdict
    reads it — so each count is exactly what removing that one
    decorator would add. Each count is the analysis's, before the
    check drops advisories in files the target does not own: a seed's
    decorator is counted in a consumer's context, where its fn may be
    invoked unboundedly though the consumer's check would not print the
    warning. A stdlib decorator is counted the same way, its fn's sites
    and findings judged in this program as though the stdlib's rows
    were the program's own, with no author-position filter (the
    stdlib's source is real, if not the bundle's): the advisory reports
    the program's own sites alone, so removing a stdlib decorator
    changes no warning, and the count says what it would surface were
    the stdlib's sites reported. Lines are sorted by path and line; the
    diagnostics and the exit code are the check's.
    `scripts/unbounded-unused.sh` aggregates the report over every DNA
    program, the in-tree corpus and `tests/hale`'s tests, and lists the
    decorators of either kind, in `dna/` and in the stdlib, that
    silence nothing in any program that reaches them.
  `--dump-alloc-summary` prints the raw per-fn summary of the program's
  own fns and loci, judged the same way: one row per declaration (a fn,
  a method, an authored hook), keyed by its site and printed
  under its name, so two declarations sharing a name (a program the
  check refuses as a duplicate top-level name) are two rows. A per-method allocation summary + call-graph
  escape/loop dataflow — with **escape-awareness** (a non-escaping local in
  a per-message handler is reclaimed at the per-delivery method-scratch
  destroy, so it isn't flagged), call-result escape tagging, and
  **loop-ranking** (a `while v < N` const counter is proven bounded) — flags
  a value allocated in a per-message handler / unbounded loop that escapes
  and **accumulates until the locus dissolves**. A whole-value replace
  (`self.f = Struct{…}`) genuinely leaks (the arena bump-allocates a fresh
  value each time); the fix is **in-place mutation** (`self.f.x = v` /
  `self.a[i] = v`), a capacity-bounded `@form` (`ring_buffer` / `lru_cache`
  / a `capacity` slot), the bus (reclaims per dispatch), or a per-iteration
  child locus. It also flags an **insert into a growing collection** —
  `v.push(x)` / `m.set(x)` where the receiver's declared type is a
  `@form(vec)` / `@form(hashmap)` locus — in an unbounded context; the
  backing buffer grows with population and frees only at dissolve. A
  `@form(ring_buffer)` / `@form(lru_cache)` is cap-bounded and excluded.
  **An insert into a form the call builds and drops is the call's own**
  (GH #2240): when the receiver is a `let` bound to a literal of the form
  (`let a = db::Args { }; a.add(x); query(a);`) that the body only calls
  methods on and hands to calls, it is no store into the locus. The form
  dissolves at the call's scope exit with what was inserted (spec/semantics.md
  § "Dissolve timing rules"), so the insert is `local`, reclaimed at the
  return (`reclaim@fn-return`), and an insert in the call's own loop is
  bounded by the call, whatever the frame, but in a `main` or `run` body
  or a literal `while true`. The binding outlives the call, and the insert
  is judged as before, when the body returns it, stores it (a field, another
  binding, a literal's field), sends it, or hands it to a callee that keeps
  it: one whose body does more with the parameter than call methods on it
  and hand it to calls, or hands it to a callee that keeps it, or a call
  the summary does not resolve; and when an owner's `accept` may adopt the
  form. (Every such insert was read as a store that accumulates until the
  caller's locus dissolves, so a per-message handler's bind list of a
  fixed handful of values was reported, and `@unbounded` said otherwise.)
  (Detection reads *declared* receiver types — params, typed `let`s, locus
  param fields — not inferred ones.) Zero corpus false positives.
  Untyped-receiver collection inserts remain deferred. See
  `notes/memory-bound-proofs.md`.

  **A String `+` is a site however it is spelled** (GH #1490). The survey
  records a concatenation where an operand is a String by what the program
  declares, never by guess: a string literal; a binding whose annotation,
  initializer (`let out = piece(0)`, `let s = to_string(n)`), parameter type
  or `for` iterable (`for s in names`, `names: [String; 4]`) makes it one; a
  field declared `String` (a locus param, a struct field, or a locus param
  written without a type whose default is a string literal), on `self` or on
  a receiver the walk types (`r.text`, `self.r.text`); a call of a fn or a
  locus method whose declared return is `String`, or of a builtin whose
  signature returns one (`to_string`); an element of a String array; and a
  concatenation, an `or`, an `if` or a block whose value is one of these. A
  binding is scoped as written (an inner `let x = 5` or a match binding
  shadows a String `x`), and what it cannot type stays unrecorded, so
  `i + 1` is never a concatenation. So `out = out + piece(i)` and `out =
  wrap(out) + sep` are the accumulator `out = out + "x"` is, judged by the
  same rules (the returned-accumulator rule below included), and so is
  `self.buf = self.buf + chunk`. `out += x` is `out = out + x`, and an
  interpolation (`f"{out}{x}"`) lowers to the same chain: each takes the
  escape of the binding it extends (returned, or stored to a field of
  `self` and flagged as before). An insert into a returned collection is
  judged as it was, stored to its locus. Before, an operand counted only as a
  literal or a name declared `String`, and a declared `String` never
  matched (the type is a primitive), so a chain with no literal in it was
  no site at all: an under-report, now closed. `@budget` and the hot-path
  lint read the same sites.

  **The reclaim boundary.** Each site carries the boundary at which its
  memory is reclaimed (the dump's `reclaim@…` column): a bus payload at
  its dispatch (`reclaim@bus-dispatch`); a non-escaping (`local`)
  allocation in a **scratch-local** free fn at that fn's return
  (`reclaim@fn-return`); everything else when its locus dissolves
  (`reclaim@locus-dissolve`), a method's or handler's local at its
  per-call scratch destroy aside, as above. Scratch-local is the class
  lowering gives a subregion of its own, freed at return after the
  return value is copied out: scalar, `String` and plain-record params,
  a scalar or `String` return, no locus literal, no method call, no publish, no `self`,
  writes only to the fn's own `let` locals, calls only within the class
  (`spec/memory.md` § "Scratch-local free fns"); the check reads the classification lowering
  reads, over the same declarations, so the two never disagree. The
  boundary is judged **relative to the loop analyzed**: a fn's return
  falls inside each iteration of a loop that calls the fn and outside
  every iteration of a loop in the fn's own body, so a function return
  is not an iteration's reclamation. A scratch-local fn called once per
  iteration does not accumulate its temporaries across the loop, and the
  temporaries of its own loop are bounded by one call, as a method's
  are. **`local` is not scratch**: a local allocation in any other free
  fn lands in its caller's arena, so when that fn runs once per
  iteration of an unbounded loop in a long-lived frame (`main`, `run`, or
  a free fn they call) it accumulates across the loop and is reported
  (it "lands in its caller's arena"). A value that escapes the fn — its
  return value, a store to `self`, a bus payload — keeps its own
  boundary; a recursive scratch-local fn keeps the locus boundary (its
  activations' subregions are alive at once, to an unbounded depth); a
  locus instantiation is not a value in its caller's arena (the
  instance's arena is its own). An instantiation of a flow child (a
  type some `release(c: T)` names) in its parent's loop is that
  iteration's when the flow's `run()` is one activation, nothing in it
  repeating without a bound: the flow is reclaimed when its `run()`
  completes (spec/semantics.md § "`release(c)` and flow children";
  GH #2027). A flow whose `run()` loops keeps its arena while it runs,
  and its literal in a parent loop still accumulates. `--dump-alloc-summary` tags a
  scratch-local fn `[scratch-local]`, or `[scratch-local, recursive]`.

  **A returned accumulator is one value per call** (GH #1490). A value
  a fn builds in an unbounded loop of its own body and returns — the
  `let mut out = ""; while … { out = out + x; } return out;` shape, or
  a `found = Row { … }` the loop replaces — is not judged as growing
  with the loop when the fn's activation has a boundary: a method's or
  handler's per-call scratch, a scratch-local fn's subregion, or, for a
  free fn that lands in its caller's arena, a caller that has one (the
  fn is reached from no `main` / `run` body, nor from a free fn of
  theirs, without a scratch on the way). Each iteration's value
  supersedes the last, and the superseded ones die at that boundary
  with the call's other temporaries, so the site counts once per
  invocation; whether the value returned accumulates is then the
  caller's question, as for any returned value — reported when a direct
  caller is a `main` / `run` body or a free fn reached from one (its
  result lands there each call: "in a fn invoked unboundedly"), not
  when the caller is a method or handler, whose scratch frees it. The
  in-loop verdict stays where there is no boundary — the fn's frame is
  such a long-lived frame's arena, so every iteration's value stays
  until the locus dissolves — and inside a literal `while true`, which
  never reaches it. RSS-validated: an accumulator of 20 iterations
  called 10k times adds nothing over the runtime floor consumed in a
  method (4.6 MB), and ~96 MB consumed directly in `run`'s loop
  (`alloc_model_rss.rs::a_returned_loop_accumulator_reclaims_with_its_activation`).

  **A write through a parameter is the owner's.** A value a body stores
  through a parameter of caller storage (a record, an enum, a tuple, an
  array: `x.b = v`, `x.inner.b = v`, `xs[i] = v`, `x.b += v`, or a binding
  of a value written so) lands in the arena that owns the caller's
  value, not in the body's frame, and nothing recycles it when the body
  returns (`spec/memory.md` § invariant 3 of the method scratch): its
  sites escape as `escaping=param-store`, never `local`. Which writes
  these are is the owned-view column's (`OwnedViews::writes_param`: an
  assignment rooted at such a parameter, the writes its positional write
  summaries start from), so a local bound from the parameter, which the
  local-place rule copies, is the frame's own, a handle's store is
  its locus's, and a write into a slot laid out inline (a fixed array of
  scalars: `x.nums = [1, 2]`, `[1; 2]`, a local holding one) takes the
  value's bytes, so the literal keeps its frame's lifetime. Within the body a `param-store` site is judged as any
  escaping one: in an unbounded loop of the body's own it accumulates
  (the record outlives the loop). Across calls the owner decides, so the
  writer's own site is not judged invoked unboundedly; each call that
  hands a writer is. A callee stores through its parameters when it has
  such a site, or hands a parameter on (by name or through a carrier) to
  a callee that does, to a fixpoint over the resolved calls; a call
  handing one any argument it may write through (the column's
  hand-offs, fresh ones included) is a site of its own, `store through
  `<callee>(..)``, placed at the call (the dump's `store` lines, which
  the leak survey reads and `@budget` does not: the callee's own sites
  are counted there). Its escape is the arena lowering publishes for the
  call (`call_site_arena`): `escaping=held-store` when every argument
  that is not fresh may only be a record `self` holds — the locus's own
  arena, until the locus dissolves, and not retired as a `self.bag.b =
  v` store is, so it persists across calls as a store to `self` does;
  `escaping=param-store` when one may be a parameter or a place the
  pass cannot name — the caller's, judged again where that caller is
  called; `local` when all are fresh — this frame's. So a handler or a
  `run()` loop handing a writer `self.bag` is reported at the call, and
  the same call handed a record its iteration builds is not. A write of
  a value the body did not allocate (`x.b = s`) is copied into the
  owner's arena by lowering but is no site, as a `self.b = s` store's
  copy is none.

  **A flow's `run()` is one activation when nothing in it repeats
  without a bound.** A flow child's arena is reclaimed when its `run()`
  returns (`spec/semantics.md` § "`release(c)` and flow children"), so a
  flow `run()` is not a long-lived frame when no frame that allocates
  into its arena — the `run()` itself and the free fns it reaches that
  land in their caller's arena — holds an unbounded loop (any loop but a
  const-bounded `for`-range or `while` counter). What it and those fns
  allocate is then the activation's, as a method's scratch is; a flow
  whose `run()` loops, itself or through such a fn (a connection serving
  many messages), stays long-lived, and what the loop allocates
  accumulates for the connection's life. A method or handler it calls
  stops the walk: its own scratch takes what its loops allocate.

  **A locus started unboundedly often asks unboundedly often.** A fn
  invoked unboundedly that starts a locus (a literal of it in its body)
  starts it once per invocation, and each start runs the locus's
  `birth` and `run` once. Each start is an instance of its own, so the
  hooks' own sites — their frame, their `self` — are not judged as
  growing; what the hooks call on another locus is shared by every
  start, and those callees are invoked unboundedly. A TCP consumer's bus
  handler handing each connection to a child that asks the program's
  HTTP handler is the case: the handler's `handle` is invoked once per
  connection.
- **Hot-path allocation contract — `@budget(alloc_per_call = N)`** (2026-07-16).
  The dual of `@unbounded`: where `@unbounded` acknowledges intentional
  unbounded allocation, `@budget` declares an *opt-in per-call ceiling* and
  the compiler **enforces it as a hard error**. On a `fn` (free or method),
  `@budget(alloc_per_call = N)` asserts the fn performs at most `N` arena
  allocations per call. The check reuses the item-1 allocation summary +
  call graph: it counts the arena-allocating literals / `@form` inserts it
  can see, **transitively through resolved (bundle-local) callees**, plus
  the known-allocating `recv` family (`recv` / `recv_bytes` /
  `recv_with_source` — the same set the hot-path lint flags); a
  loop-nested allocation, or a call to an allocating fn inside a loop, or
  recursion, is **unbounded per call**. `N = 0` is the zero-alloc
  certificate — the strongest form, for a per-datagram handler or decode
  helper the runtime calls on the hot path with a guarantee it touches no
  arena. Opaque calls other than the `recv` family are outside what the
  budget sees (the same boundary the escape analysis draws); pair the
  contract with `recv_into` + a reused `BytesBuilder`. fn-only; stacks
  with the other contract decorators (see § Decorator stacks below,
  which is also where `@budget(alloc_per_call = 0)` against
  `@unbounded` is settled). A violation reports the measured count and
  points at every offending allocation with the fast-path fix.
- **Effect assertions — `@effects(...)` and its `@no_*` sugar**
  (GH #265, 2026-07-29). `@budget`'s discipline generalized from
  allocation *count* to effect *classes*: an opt-in contract at a root
  the author cares about, inferred everywhere else, enforced as a hard
  error. **One surface, one engine, one classified frontier** — not a
  family of independent flags.

  The general form is `@effects(...)`:

  ```hale
  @effects(none: {syscall, block})   fn decode(b: Bytes) -> Msg { ... }
  @effects(none: {time})             fn backoff(n: Int) -> Int { ... }
  @effects(publish: {OrderFill})     fn route(o: Order) { ... }
  ```

  `none: {…}` forbids effect classes; `publish: {…}` declares the
  allowed publish set (exact, because the topic set is closed). The
  classes are `syscall`, `block`, `time`, `entropy`, `env`, `ffi`,
  `publish`, `spawn`, `recursion`, `alloc`, `secret_use` and `stdio`.

  `stdio` (2026-10-19) is a write to standard output or standard error:
  `println`, `print`, `eprintln`, `eprint`,
  `std::io::stdout::write_bytes`, and the `std::process` residency
  dumps, with every Hale-source stdlib body that reaches one. It is a
  **sub-class of `syscall`**: every carrier of it carries `syscall`, so
  `none: {syscall}` and `forbid reaches(G, effects(syscall))` see it as
  before, and a closed set naming `syscall` (`only:`, `@phase_effects`,
  `causes:`) admits it. `std::test`'s assertions keep their pure rows
  (a test's verdict, not the program's output). The effects manifest
  and the topology artifact's derived effects name it beside
  `syscall`.

  The `@no_*` family is **documented sugar**, desugared at parse time
  so the checker has exactly one shape to interpret (a flag can never
  drift from the general form):

  | sugar | means |
  |---|---|
  | `@no_syscall` | `@effects(none: {syscall})` |
  | `@no_block` | `@effects(none: {block})` |
  | `@no_ffi` | `@effects(none: {ffi})` |
  | `@no_publish` | `@effects(none: {publish})` |
  | `@no_spawn` | `@effects(none: {spawn})` |
  | `@no_recursion` | `@effects(none: {recursion})` |
  | `@deterministic` | `@effects(none: {time, entropy, env})` |

  All stack with each other and with `@hot` / `@budget(...)` /
  `@unbounded`, in any order (§ Decorator stacks), so the full hot-path
  certificate is one line:
  `@no_block @no_syscall @deterministic @no_recursion @hot
  @budget(alloc_per_call = 0)`.

  **Where each class's truth comes from.** `syscall` / `block` /
  `time` / `entropy` / `env` are queries against the **fully
  classified stdlib registry** — all 327 surface entries carry an
  `EffectSet` in `hale-types::stdlib_surface`, with zero unclassified
  residue (pinned by a test). The classification distinguishes
  *reading* an effect source from operating on a *supplied value*:
  `time_from_unix(n)` is deterministic while `monotonic_ns()` is not;
  `http::parse_request` is pure while `http::get` is blocking I/O.

  **A classification is a property of the call, never of a
  placement** (GH #791). `block` means "this waits", and the registry
  row says so unconditionally: `std::time::sleep` carries `block` on
  every pool, because on a classic pool it really does hold that
  pool's OS thread. It has to be unconditional — a locus TYPE is
  placed per *instance* (F.31), so the same method can run on an
  async_io pool for one field and a classic pool for another, and a
  free fn has no placement at all; a fn-grained certificate that
  depended on placement would have no single answer. So `@no_block`
  refuses a handler that sleeps even where that sleep parks, and the
  `.hale.effects` manifest reports `block` there. Where the worker
  *is* held is a question about a placement, and the one check that
  knows a placement — the placement-implied advisory below — is the
  one place that answers it.

  **Incompleteness fails closed, in both of its forms.** An entry
  present but *unclassified* is treated as may-do-anything and
  violates every assertion. So is a `std::` path with **no registry
  row at all** — the two used to be asymmetric, and that asymmetry
  was a soundness hole: an unclassified row failed closed while a
  whole unregistered namespace read as pure, silently certifying
  calls into it. "Absent" and "unknown" are the same claim, and
  neither can be certified.

  The **language builtins that write to a stream** (`println`,
  `print`, `eprintln`, `eprint`) are syscall-class. They are not
  `std::` paths, so they once sat outside the frontier entirely and
  a `@no_syscall` fn could print freely — while the diagnostic for
  `std::io::fs::*` described the syscall class as covering "stdio".
  Writing to a stream is a `write(2)`; it can block, and a hot-path
  certificate that permits it is not certifying what it claims.

  `ffi` matches
  bundle-local `@ffi` declarations. `publish` and `spawn` are
  **syntactic** — `Topic <- v` and `Child { … }` are effects the
  language expresses directly, recorded as effect *sites* on the
  summary rather than as call edges. `recursion` is a graph property.

  **Reachability follows handles, not just paths.** A call made on a
  value — `reader.slurp()`, `resolver.get(…)` — is a real edge, and
  the analysis resolves the receiver's declared type to walk into
  the method body. This includes the part of the standard library
  that is **written in Hale** (`hale-stdlib`): those bodies are fed
  to the callgraph, so their effects are *inferred from the
  implementation* rather than declared in a table that can drift.
  Witness paths through a stdlib locus are rendered in the public
  spelling (`std::cli::Resolver::get`), never the internal mangled
  name.

  This matters more than it sounds: the locus-with-methods shape is
  the idiomatic way to do I/O in Hale — the same shape a violation
  diagnostic recommends as the fix. Moving an effect behind a locus
  the asserting fn still calls does not make it unreachable, and the
  checker must not confuse the two.

  **Diagnostics carry the witness path** — the call chain from the
  asserting root to the offending leaf, which `@budget`'s fixpoint
  structurally could not produce:

  ```
  effect assertion violated: `on_tick` must not reach `block`, but reaches
    on_tick -> helper -> nap [std::time::sleep — a blocking operation …].
  ```

  plus a second diagnostic at the leaf itself.

  **A leaf inside the stdlib is a note, never a line of your
  source** (2026-09-20, GH #856). The analyzer walks into the
  Hale-source stdlib, so the offending leaf is often a stdlib body —
  and that body parses in a coordinate space of its own, starting at
  offset 0, which is also where your first file starts. The leaf
  therefore carries no position in your seed, and no channel invents
  one: `hale check` prints it as

  ```
      note: the `alloc` effect happens here (in the standard library, io_tcp.hl:118:18)
  ```

  under the finding, `--json` emits it with `"file":""`,
  `"line":0`, `"col":0` and the stdlib location in its `message`,
  and the language server does not publish it as a document
  diagnostic at all — there is no range in the open file to give it.
  The witness path in the finding's own message is what names the
  route. Before this, the leaf's offset was tested against the seed's
  file windows like any other: past the seed's end it landed nowhere,
  and in a seed large enough to contain the number it was reported at
  that line of that file — a squiggle on code with nothing wrong
  with it.

  **Boundaries:** opaque callees outside the classified frontier are
  not seen (the same soundness boundary the escape analysis and
  `@budget` draw); `@ffi` labels are trusted, not verified; a computed
  publish subject cannot be proven in-set and is reported. `@no_panic`
  remains a separate track — disposition coverage + index-op
  selection, not leaf reachability.
- **Quantitative budgets — `@budget(<dim> = N)`** (GH #265 step 5,
  2026-07-29). `@budget` counts more than allocations now; dimensions
  compose in one clause, comma-separated:
  - `stack_bytes` — worst-case stack depth as a **DAG longest path**
    over estimated frame sizes. Acyclicity is the precondition, which
    is why this pairs with `@no_recursion`: a cycle reports
    *unbounded*.

    **What the estimate rests on** (#326, examined 2026-08-03). Frames
    are estimated from declared shapes: 32 bytes of call overhead, 8
    per parameter, 8 per local — except an array local, charged its
    declared extent (`N × width(elem)`). That unit is close to right
    *because of Hale's memory model, not by luck* — structs and
    string/bytes buffers are arena-allocated, so a local is a pointer
    and almost nothing but scalars is ever on the stack. The same
    estimator in C would be wrong by orders of magnitude. The premise
    is pinned by tests (`hale-codegen/tests/stack_budget_premises.rs`)
    precisely because it is load-bearing: if a shape ever became
    stack-allocated, the estimate would silently under-count by the
    size of that shape.

    That is not hypothetical — it happened once. GH #767 moved a
    non-escaping `[c; N]` literal onto the frame (see
    `spec/memory.md`), which is why an array is now charged its extent
    rather than a pointer's 8 bytes. The charge is unconditional: an
    array that still takes the arena path is over-charged, which is
    the safe direction for a bound whose contract is "the real frame
    is no larger than this".

    Inlining, the other obvious worry, cuts the safe way: the model
    charges `CALL_OVERHEAD` per level of call depth and inlining
    removes levels, so it strictly reduces the term the model spends
    most of its budget on.

    **What the estimate does NOT cover.** Storage the optimizer
    introduces is invisible to any source-level model — register
    spills above all. We build `-O3` with `target-cpu=native`, so on
    an AVX-512 host a spilled vector register is **64 bytes** against
    a model whose unit is 8, and a vectorized loop can consume
    hundreds of bytes with no source local to explain it. Inlining
    amplifies this by merging live ranges, which is what produces
    spills — the risk is merged *pressure*, not merged locals.

    So: the bound is a **structural** estimate over declared shapes,
    not a machine-level guarantee and not WCET. It is sound against
    everything the frontend can see and silent about everything the
    backend adds. Treat it as a bound on *program shape* — call depth
    and declared locals — and not as a promise about bytes of hardware
    stack. Settling the latter needs post-codegen measurement
    (LLVM's `.stack_sizes` section), which is not wired up; `hale
    check`'s diagnostic already says "estimated from declared shapes",
    and this entry now matches that honesty rather than exceeding it.
  - `block_points` — how many blocking operations one call may reach
    (`0` is `@no_block`; `1` is "may wait once, on its own socket").
  - `publish` — publishes per call. `@budget(publish = 1)` **is** the
    exactly-once-reply contract the issue sketched as `@replies`,
    falling out as a count rather than a bespoke analysis.
  - `fanout` — transitive subscriber **deliveries** one call causes,
    read off the bus graph. This is the amplification/backpressure
    property no per-fn count reveals: a handler publishing to a
    200-subscriber subject amplifies 200×.

    Counted over RUNTIME REGISTRATIONS, per message, and
    transitively (GH #476 Change 5h). One `subscribe` declaration
    on a locus arranged with `replicas = 3` is three deliveries; a
    publish reaching a relay that republishes is charged its
    onward deliveries too, multiplied by the number of handler
    executions that reached it; and because one message carries
    one KEY, the recipients of a keyed publish are the ones that
    key selects — `where key == replica` costs one delivery, not
    one per replica. The maximum is taken over the key values the
    publish site can produce, and over the conformers of one
    interface dispatch, each scenario costed whole before any
    comparison. An unknowable count — a computed subject, a
    subscriber population the arrangement does not enumerate, a
    subject bound to a transport, an unknown key filter with a
    live registration — is *unbounded*, never a guess.

  A contributor inside a loop saturates to unbounded, matching
  `alloc_per_call`'s per-call semantics — except where the
  contribution is exactly ZERO, since repeating a publish that
  reaches no registration still reaches none.
- **Phase-indexed effects — `@phase_effects(...)` on a locus**
  (GH #265 step 6, 2026-07-29). The lifecycle model expresses what a
  function-level effect system cannot:
  `@phase_effects(birth: {alloc}, run: {})` **is** the DO-178 "no
  dynamic memory after initialization" discipline, stated directly
  rather than assembled from two unrelated flags. Each phase names
  the classes it may perform (`alloc`, plus the `@effects` classes,
  **including declared user classes** — #392 closed the contract
  over the live class universe like `only:`, with the same
  atomic-only complement; the hardcoded built-in list was the
  documented deficiency); a phase omitted is unconstrained, a phase
  with `{}` forbids everything. Phases resolve to lifecycle hooks
  (`birth`, `run`, `drain`, `dissolve`, `accept`, `release`) or to
  any member fn / handler by name.
- **`@no_panic` — disposition coverage** (GH #265, 2026-07-29).
  Deliberately *not* an effect class: this is a syntactic property of
  a body, not a query over the classified frontier. A fn asserting
  `@no_panic` must have no reachable trap — no explicit `violate`, no
  fallible expression dispositioned `or raise` (which propagates
  rather than handles), no trapping index form. `or discard`, a
  substitute value, and `or handler(err)` all satisfy it.
- **The conformance loop — checking the checker** (GH #265 step 7,
  2026-07-29). Static classification is a *claim*; the running
  binary is the oracle. `crates/hale-codegen/tests/
  effects_conformance.rs` compiles programs carrying assertions,
  runs them, and samples the runtime's own counters
  (`std::diag::syscall_count` / `heap_alloc_count`) around the
  certified call: a fn certified `@no_syscall` that performs a
  syscall, or `@budget(alloc_per_call = 0)` that allocates, is **a
  caught soundness bug in the analysis itself** — the one class of
  defect that "the checker says what I expect" testing cannot find.
  A negative control asserts the oracle detects the effect when it
  genuinely happens, so the conformance checks can never pass
  vacuously. Same philosophy as GenMC-in-CI, applied to effects.
- **The `.hale.effects` manifest + CI gate** (GH #265 step 7). The
  manifest is a **behavioural fingerprint**: every fn's declared
  contracts *and* its INFERRED effect set (`does={…}`), stable-sorted
  for diffs. `hale check <target> --dump-effects-manifest` writes it;
  `--check-effects-manifest <path>` diffs against a committed
  baseline and **fails the build** when the program's effects change,
  printing which fn gained or lost what. A program whose check has
  an error has no manifest: either flag prints nothing on stdout and
  `check failed: no effects manifest` on stderr, nothing is diffed,
  and the exit code is the check's; warnings alone do not block it.
  That catches the case
  annotations cannot: a handler that quietly starts doing filesystem
  I/O shows up as `+ Api::emit … does={syscall,publish,alloc}` in
  review even though no annotation changed. Regenerate deliberately
  with the dump flag when the change is intended. The inferred sets are the snapshot's effect rows, the
  walk `hale replay`'s live-effects gate reads too: a call into an
  imported seed resolves through the import renames (the names codegen
  resolves), so a fn's `does={…}` includes what it does through the
  seeds it imports. Before F.40 phase 3 the manifest's walk stopped at
  the seed boundary and under-reported those effects; an imported
  fn's own rows stay out of an app's manifest.
- **Corpus-wide conformance** (GH #265 step 7). Beyond the per-test
  runtime oracle, a sweep over the whole in-tree `.hl` corpus asserts
  three properties everywhere real code lives: no reachable stdlib
  call lands on an **unclassified** registry row (an unclassified
  leaf silently weakens every assertion over it, so frontier
  completeness must not rot as the corpus grows); inference is
  **deterministic** (the same program inferred twice yields identical
  sets — otherwise manifests diff spuriously); and every corpus
  program carrying an assertion **satisfies** it.
- **The `.hale.effects` manifest** (GH #265 step 7). `effect_manifest`
  / `render_effect_manifest` emit the whole program's declared
  contracts in a stable, sorted line format alongside `.hale.topo`.
  Declaration-only at v1 (inferring a full effect set per fn is the
  effect-rows-on-function-types slippery slope the issue defers);
  what it buys today is that an effect **regression** — a handler
  that quietly lost a contract — shows up as a one-line diff in
  review, the way an API break shows in a `.d.ts` diff.
- **Cross-actor causality — `@effects(causes: {…})`** (GH #265,
  2026-07-29). The call graph stops at a publish; the **bus graph
  continues**. Because Hale's message graph is declared over a closed
  topic set, "this handler, by publishing `orders`, can transitively
  cause a filesystem write in the audit subscriber" is a checkable
  property — the compiler walks publish sites → subject → each
  subscriber's inferred effect set. The diagnostic names the causal
  path (`Api::handle -> subject Orders -> Audit::on_order`). Only
  effects reached THROUGH the bus are reported; direct effects are
  the `none:` form's job. Actor systems without a declared message
  graph structurally cannot offer this.

  Judged over the canonical model since GH #476 Change 5f, which
  makes three things true that the earlier walk got wrong. A
  handler whose effects are not fully classified leaves the law
  **`uncertified` WITH its reason**, rather than reporting every
  class it never proved — and uncertified is reported, not silent,
  so a subject the walk cannot even start from (a body outside the
  analyzable universe) now says so. A class the
  walk DID prove survives whatever else is unknown, so a law a
  known effect already violates reads as violated. And delivery
  joins on WIRE IDENTITY: a literal `"t" <- …` send is judged
  exactly like the declared spelling it lowers to, an outbound
  binding makes the closure uncertified rather than silently
  ending, and a keyed publish that cannot meet a subscription's
  predicate is not a reach at all.
- **Backward causality — `@effects(depends: {…})`** (#330,
  2026-07-31). The dual of `causes:`. `causes:` walks the bus graph
  forward; nothing walked it backward, so an independence claim
  between two parts of a bus graph was unenforceable — a dependence
  routed through one republishing intermediary is invisible in every
  declaration on the depending locus, whose `bus {}` block names only
  the innocent subject it directly subscribes to. `depends:` is a
  COMPLETE declaration of the subjects that may transitively reach any
  of the locus's handlers, and the diagnostic names the path
  (`subject SumLookup -> Launderer -> subject Recalled ->
  StatedCarry`). **Locus-level**: dependence enters through
  subscriptions, which are declared per-locus, so a fn-level
  `depends:` is a parse error rather than a silent no-op. Opt-in on
  measured grounds — over a real application (428 topics, 114 loci)
  transitivity adds nothing beyond the `bus {}` block for 87% of loci,
  so a mandatory form would be redundant far more often than
  informative. The closure is over the **bus graph**: influence
  travelling outside it (see shared state below) is not part of it.

  Judged over the canonical model since Change 5g. The backward
  walk is SUBSCRIPTION-grained — it carries the actual `subscribe`
  rows, so an unrelated wildcard or a disjoint key filter on the
  same wire cannot manufacture an upstream — and it climbs reverse
  CALLS, so a publish inside a free helper belongs to every locus
  that can reach that helper. A stdlib interior that publishes
  (`std::log::Logger.info` computes `log.<path>` and sends from
  inside its own body) is a publisher like any other. A
  declaration may name the topic or its wire subject; they address
  one endpoint. An operand naming nothing is `invalid` rather than
  a violation report about the subjects it failed to cover. And
  where the model cannot complete the walk — an inbound `listen`
  route, a computed publisher, a caller reached through a call it
  cannot follow — the law is `uncertified` with that reason,
  provided the residue is REACHABLE: an unfollowable call in a
  function nothing executes withdraws nothing.
- **User-declared effect classes — `effect NAME;` and
  `@effects(is: {…})`** (#345, 2026-08-01). A program may name its own
  effect classes and have them propagated by the same engine, with the
  same witness paths:

  ```
  effect money;

  @effects(is: {money})
  fn charge(cents: Int) -> Int { … }

  @effects(none: {money})
  fn price(n: Int) -> Decimal { … }   // violates if it reaches charge
  ```

  Grounded exactly like a built-in. The objection to user effects is
  that they have no frontier — that `@no_money` could only mean "no fn
  somebody remembered to annotate". But effects worth checking are
  about interaction with the outside, and that IS the frontier: money
  moves when the processor is called, the ledger row is written, the
  settlement is published. So `is:` adds rows to the classification
  that already exists rather than introducing a second kind. **The
  compiler owns propagation; the program owns classification** — the
  same split the stdlib registry has, with a different owner.

  Classes are interned as indices and occupy the free bits above the
  ten built-ins — `EffectSet` is a u64, so 54 are available.
  Overflow is an **error at the declaration**, not a saturating
  no-op: a class with no bit unions as PURE, so `none: {…}` on it
  would certify a fn that reaches a declared source. The analysis
  fails closed everywhere else and must here too.
  Classes cross seed boundaries. Each seed interns its own names from
  zero, so the merge unions the tables and rewrites each seed's
  indices before concatenating items — without that, two seeds' class
  0 share a bit and a `none:` on one is checked against the other.
- **An indirect call fails closed** (#353, 2026-08-03). A call
  through a function-typed parameter reaches the call graph as an
  unresolved callee, indistinguishable from a call to an unknown free
  fn — which contributed nothing. So `@no_syscall` on a fn whose body
  is `return f(v);` typechecked while the program performed the
  syscall, and `@budget(alloc_per_call = 0)` leaked identically. Every
  certificate the language offers ran through one hole, function
  pointers being the first genuinely open-world construct in the
  language. An indirect call is now treated as **may do anything**:
  unclassified for the effect classes, unbounded for the quantitative
  dimensions. Deliberately conservative rather than exact — Hale is
  whole-program and closed-world, so the target set IS enumerable and
  exact resolution is possible, but a certificate wrong in the safe
  direction beats one wrong in the other, so the conservative form
  lands first and precision becomes an improvement rather than a
  correctness fix.
- **An indirect call reaches the program's function values** (F.40
  phase 3, E5). An indirect call is a call through a function-typed
  parameter, through a local the analysis does not follow to one
  function (a binding chosen by a branch, a reassigned binding, one a
  loop reassigns, a binding read from a field or a call's result), or
  through a computed callee (`pick()(x)`). A function value only
  arises from a function's name read as a value — there is no lambda,
  and the FFI refuses function-pointer types — so the closed world
  enumerates what such a call can reach: the functions some expression
  of the whole program (its imported seeds and the standard library
  included) reads as a value — an argument, a `let`, a struct field,
  a params default, a return — whose parameter count is the call's and
  whose declared signature can be the callee's declared type (a
  function-typed parameter's, or every declared field of the name a
  local was bound from; a type alias or a generic matches anything).
  Each is judged as the call of that function, and a certificate names
  it: `@no_syscall` on a fn whose body is `let f = if c { pid } else {
  pure }; return f();` is violated through `pid`. The standard
  library's router is this case: `add_fn` reads its handler as a
  value, so a dispatch reaches the registered handlers of the route's
  type, and a clean handler keeps an exact certificate. A call no
  function value of the program can be — none of its type is ever
  read as a value, or the program reads a locus method as a value,
  which the analysis does not follow (and the build does not lower) —
  stays the **may do anything** call above. Until this, a call through
  a local the analysis did not follow was a call to nothing, and a
  certificate over one was false (a classified correction).
- **Closed effect contracts — `@effects(only: {…})`** (#354,
  2026-08-03). The dual of `none:`. `none:` forbids a listed set and
  permits everything else, which makes it **rot**: expressing "this
  handler only allocates" requires enumerating every other class, and
  adding a class to the language silently widens every such contract —
  the annotation still reads "only alloc" and no longer means it.
  Nothing fails; the certificate quietly weakens. `only:` states the
  permitted set and is checked against the **complement computed at
  check time** from the live class universe (the ten built-ins plus
  every declared user class). Nothing is written down that can go
  stale, so a class declared after the contract was written is outside
  it automatically. Rendered separately from `none=` in the manifest —
  a reader must be able to tell a closed contract from an open one,
  because they age differently.
- **Composed effect classes — `effect NAME = { A, B };`** (#354,
  2026-08-03). A class may be DEFINED as the union of others. A
  composed class owns **no bit**; its mask is its members', which
  yields both useful directions with no additional analysis:
  forbidding `io` tests against `syscall|block` and catches either,
  and a fn that reaches a syscall carries `io`. This also repairs a
  fail-open in `@deterministic`, which desugars to a hardcoded
  `none: {time, entropy, env}` and therefore could not see a
  user-declared class: `effect wallclock = { time };` puts the time
  bit in the class's mask, so the existing contract catches it with no
  new mechanism — and it stays opt-in, since an atomic class like
  `money` is correctly *not* swept into determinism. A definition
  cycle resolves to no effect at all, so every contract naming it
  would hold vacuously; cycles are rejected.
- **Synchronized access is blocking and non-deterministic** (#340/#341,
  2026-08-01). A `sync`-bearing form takes a lock, so a call reaching
  one contributes `block`, and a read through one defeats
  `@deterministic` — another pool can change the value between two
  calls with identical arguments. Attributed because **placement is
  not static**: once placement can be swapped at runtime, whether a
  mutex ever contends is undecidable at compile time, so a certificate
  reading "never blocks, we are single-pool today" would be
  invalidated by a later swap. A form with no `sync` discipline takes
  no lock and stays certifiable.
- **Supervision coverage — `@supervised`** (GH #265, 2026-07-29). A
  locus marked `@supervised` asserts that every locus in its subtree
  has a failure policy in scope — an `on_failure` on itself or an
  ancestor. A locus with children and no policy above it is reported
  by name: a failure there has nowhere to go. The declared ownership
  tree makes this a tree walk; it is the static supervision-coverage
  property the actor world has wanted for decades.
- **`@secret` params — a LINT, not a certificate**. A parameter
  declared `@secret name: T` reaching a bus publish or a log / file
  sink in the same fn body is reported as a **warning**.

  It is not a proof. "Must not reach a sink" is a whole-world
  property; this is a local walker over one body that follows no
  calls and tracks no aliases, and the fragment it walks is narrower
  still — `then` branches but not `else`, no `match`, no `let`, no
  assignment. Anything outside that fragment is absent from the
  result rather than surfacing as `uncertified`.

  The default traversal stays narrow deliberately: widening it fails
  programs that compile today, and a lint that grows teeth in a point
  release is a userspace break even when every new finding is a real
  bug. **`hale check --strict-secret`** runs the
  widened walk: every branch (including `else`, `else if`, and both
  block and EXPRESSION `match` arms), alias propagation through `let`
  and tuple destructuring, and `uncertified` for anything it cannot
  follow — an unfollowed call, a field store, a return. It is loud,
  which is the honest signal that one body's reasoning is not a
  containment proof.

  The expression walk is **exhaustive by construction**: it has no
  catch-all arm, so adding an `Expr` variant fails the build rather
  than opening a laundering route. Branch taint is shared rather than
  merged per-branch — imprecise in the over-tainting direction.

  **Composite rendering does not open a route** (GH #469). Making
  structs, tuples and arrays printable widens exactly the surface
  this lint guards, so the interaction is stated rather than left to
  be rediscovered: the walk keys on the *mention* of a tainted name
  and recurses through calls and binary operators, and an f-string
  desugars into a concatenation of `to_string` calls over the very
  expressions the author wrote. So `println(f"{creds}")` is flagged
  on the same grounds as `println(creds.token)` — the argument
  mentions `creds` either way. Whole-value rendering is not a new
  hole; it is the same hole at a coarser grain.

  The exclusions in the printable set (see
  `spec/semantics.md` § "Rendering values as text") carry the rest:
  a **locus never renders**, so there is no printable path to the
  `params` of a `@sealed` locus, which is the containment this
  section's guarantee half depends on.

  What is genuinely new and genuinely unguarded: a secret held in an
  ordinary `type` field with no `@secret` marker anywhere renders
  when its record does. That was already true of
  `println(creds.token)` — there is no taint to key on either way —
  so it is a limit of the marker, not a regression.

  For a guarantee rather than a lint, see § Secrets below.
- **Inferred effect sets + symbolic cost** (GH #265, 2026-07-29).
  `frontier::infer_effects` computes the transitive effect set of ANY
  fn — no declaration required — which is what feeds the causality
  check and lets the `.hale.effects` manifest report inferred sets
  alongside declared contracts. (Effect rows on function *types*
  remain the deferred slippery slope; a manifest is a report, not a
  type.) `cost_expression` renders a structural cost —
  `O(n^k)` in nesting depth with a step estimate — explicitly **not
  WCET**: the first-filter triage shape, meaningful only for a fn
  already proven bounded.
- **Placement-implied contracts — the assertion you don't write**
  (GH #265, 2026-07-29). A locus placed
  `cooperative(pool = X) where async_io` shares that pool's single
  worker; a blocking operation reachable from one of its handlers
  holds the worker and stalls every other locus on the pool. Since
  the placement already declares the intent, the compiler enforces it
  **with no annotation at all**: an unannotated handler on an
  async_io pool that reaches a blocking call gets a warning naming
  the chain and both fixes (move the work to its own pool, or assert
  `@no_block` to have it enforced as an error). Advisory rather than
  hard, because a lone locus owning its pool may block deliberately;
  writing an explicit assertion suppresses the advisory (the author
  is engaged, and the enforced error replaces it). This is the class
  of bug that shipped as a downstream latency mystery — a sleeping
  handler holding an engine pool — now visible at compile time.

  **The pools are the deployed root's** (F.40 phase 3, the entry's
  consumers). The async_io pools read are those of the `main locus`
  the build deploys, the entry row's entry
  (`spec/semantics.md` § "The entry locus"); another `main
  locus` (rule 1's error, the entry being the last) and an imported
  library's are not deployed, and their `placement { }` entries imply
  nothing.

  **The leaf set is `block` minus what parks** (GH #791, 2026-09-20).
  Waiting stalls co-scheduled loci only if it holds the worker, and
  on an `async_io` pool some waits do not: the runtime swaps the coro
  out and the drain loop continues. Those leaves — `std::time::sleep`
  (the timer-only park), the `io::tcp`, `io::tls` and `io::udp`
  accepts, dials, handshakes and receives, the `std::http` client's
  calls, and, since they run on a helper thread while the coro is
  parked (GH #2532, `spec/runtime.md` § "File calls and name lookups
  park too"), `io::fs::*`, `io::file::read_line`, `net::resolve` and, since v0.55.0,
  `std::process::{run, run_with, wait}` and `io::stdin` reads — are exempt from THIS advisory
  (`stdlib_surface::ASYNC_IO_PARKING`, enumerated from the park lowering,
  each entry naming its runtime primitive). Everything else still warns.
  The
  exemption is per-LEAF: a handler that both sleeps and blocks is
  still reported, with the witness naming the blocking leaf.

  Without this, the fix for the bug above (the timer-only sleep park)
  turned its own reproducer into a correct program that the advisory
  still flagged — and the fix it suggested, `@no_block`, is a compile
  error on that program.
- **String-match advisory — opt-in** (GH #1995 S5). Three or more
  `if` tests in a row comparing one String place (a local, or `self` and
  its fields) with string literals by `==` — the links of one `else if`
  chain, consecutive `if` statements, or both, each condition one
  comparison or an `||` of comparisons on that place — get a warning at
  the first test, naming the place and the count and showing the
  `match` they read as (spec/semantics.md § Or-patterns, § Matching
  strings). A link testing anything else, a final plain `else` or any
  other statement ends the run; code that already matches is never
  flagged. Reported only under `--warn-string-match`, on `hale check`
  or `hale verify`; without it no verb reports it, `verify` included:
  `verify` fails on any finding, advisories too, and this one is a
  suggestion — over the in-tree `dna/` library it names 150 ladders,
  which an always-on rule would turn into 150 verify failures. The
  stdlib's source, and stdlib text an expansion appends to the program
  (the api runtime, the streamed body readers, the TCP substrate), is
  never reported. Syntactic, over the program as written
  (`crate::string_if_chain`).
- **Hot-path allocation lint — opt-in advisory** (2026-07-16; opt-in
  since GH #1948, 2026-11-15). Its warnings are reported by `hale
  verify` (the discipline gate, which fails on any finding) and by
  `hale check --warn-hot-path`; `hale check`, `build`, `run`, `test` and
  the editor report none, and a `@hot` fn's findings are errors
  whatever is asked. It was on by default until then, and a first
  program came out full of it: a `let x = Locus { … }` in a plain
  `while` in `fn main`, a child born in a handler of a service with a
  handful of messages. Neither is a path anyone certified hot, and
  the lint cannot tell one from the 10k/s read loop it was written
  for; the author can, with `@hot` on the path that is, or by asking.
  The rest of this entry is what it finds when it runs. Two
  loop-scoped anti-patterns get a **warning** (never a build failure), so
  the allocation-free shape is the path of least resistance rather than
  expert folklore: (1) a **locus** (its own arena / heap buffer) or a
  `std::bytes::BytesBuilder` instantiated inside a loop — hoist it to a
  reused field; (2) an **allocating `recv`** (the `recv` family) in a loop
  — use `recv_into` with a reused `BytesBuilder`. Both accumulate in the
  method scratch until the enclosing method returns, and a `run()` read
  loop never returns. Loop-scoped keeps the signal clean (per-iteration is
  the unambiguous case); a plain value struct/type literal is not flagged
  (only loci and heap-bearing builders), and a per-invocation
  instantiation outside a loop reclaims at method exit. This is the
  conservative advisory; `@budget` is the strict opt-in contract
  built on the same intent.

  Gap D extensions (2026-07-17): (3) a locus / `BytesBuilder`
  instantiated **anywhere in a bus handler** (not just a loop) — a
  handler runs per message, so a per-call instance is the
  ~4.5 KB/frame class; hoist it to a reused field. (4) **`accept`
  without `release` on a daemon-shaped locus** — declaring
  `release(c: C)` marks `C` a flow child (reclaimed when its `run()`
  completes); without it every accepted child is RESIDENT until the
  parent dissolves, so a parent whose `run()` loops forever grows
  O(accepted children). The daemon signal is a literal `while true` in
  its `run()`, or a `run()` the starvation law's classifier says never
  returns: a terminal `while !self.draining` (the drain-aware loop
  § Drain cascade recommends), or a `while` on a Bool param no member
  assigns whose default keeps it looping (GH #2027). Run-to-exit
  accept examples stay silent.

  GH #1947 (2026-11-15): (5) an **appending assignment that copies the
  whole String on every iteration** — `s = s + …`, `s += …` or
  `s = f"{s}…"` in a loop, where an append no longer copies otherwise
  (spec/stdlib.md § "Building a String"). Two shapes: the target is a
  local declared outside the loop and the loop also reads it in a way
  that may keep the value (anything but the reads spec/stdlib.md
  § "Building a String" lists as keeping nothing — an operand of `+` or
  of a comparison, a slice, an argument of a call that keeps none, the
  append's own read: the same list lowering reads without giving the
  buffer up), which gives the local's buffer up before each append —
  reported with that read as its step. A read is not reported when the
  statements after it in its own block start the local afresh (a plain
  assignment: `tok = ""` after handing `tok` on) or leave the frame
  (`return`, `fail`) before any append to it, nor when it is in a
  `return`, a `fail` or a plain assignment to the local itself; the next
  append then copies a fresh value, or never comes. The other shape: the
  target is a place other than a local or a field of
  `self` (`rec.body`, `self.page.body`), which builds a fresh String
  the size of the whole each time. The message names the fix: read the
  local after the loop, or build in a local, or in a
  `std::bytes::BytesBuilder`. A place is judged a String when an
  appended operand is a string literal, or, for a local, when its `let`
  is annotated `String` or initialized with a literal; an append to a
  local declared inside the loop starts afresh and is silent. Read
  from the allocation summary's `quadratic_appends` rows
  (`hale_types::string_append`).

  **The lint is a law over the allocation summary's rows** (F.40 phase
  3). It walks no body of its own: each finding is a row's site or call
  where it is written, read with the row's context (a bus handler, `@hot`,
  `@unbounded`), and the allocating `recv` family is the one list
  `@budget` reads. So it sees what the summary sees — a locus
  instantiated in a loop inside a publish's value or a bare `{ … }`
  block is a finding, and so is one inside an index expression's
  subscript, which the summary walks as it walks any operand.

  **A finding is where its statement is, and nowhere else** (2026-11-03,
  reported from hale-lang/voice). The copies the owned-view pass adds
  are found per statement and read back by the statement's span, so a
  span names one statement of the bundle: the JSON codecs the compiler
  generates (a record's `from_json` / `to_json`, an api surface's
  codecs) parse in a space of their own past every file, each
  program's past every other's, never at a file's offsets. Before, they
  parsed at offset 0, and a store written once in a method with no loop
  read as "copied here in a loop" whenever a generated decoder's loop
  had a statement at exactly its offsets, which an edit anywhere earlier
  in the bundle could bring about. A diagnostic inside a generated codec
  names it as that (`in the code the compiler generated for …`), not
  a position in a file.
- **`@hot` — hot-path certification** (Gap D, 2026-07-17). The layered
  escalation between the opt-in advisory and `@budget`'s counted
  ceiling: `@hot fn` certifies "this is a 10k/s-class path" and (a)
  **promotes the hot-path lint's findings inside that fn to hard
  errors** (prefixed `@hot:`), and (b) enables two stricter,
  perf-only hints that would nag as defaults: `.snapshot()` /
  `.finish()` in a loop or handler (each call copies the builder's
  full contents — prefer the zero-copy `.view()` / `.text_view()`),
  and a whole-struct replace of a direct self-field (post-Gap-A the
  replaced String clones retire, so this is no longer a leak — but
  each store still pays a clone + retire per heap field where
  in-place scalar mutation is allocation-free). fn-only; stacks with
  a following `@budget(...)`:
  `@hot @budget(alloc_per_call = 0) fn send(...)`.
- **Anchor-retirement verdict flip** (Gap D, 2026-07-17). The item-1
  survey's model learned what Gap A's runtime now does: a whole-field
  `self.<f> = Struct { ... }` replace of a struct whose fields are all
  scalar / `String` reclaims at the enclosing method's activation
  boundary (the struct bytes memcpy in place; replaced String clones
  retire and recycle — RSS-validated flat over 1M replaces), so such a
  site invoked unboundedly is no longer reported. The conservative
  verdict stays for: structs with `Bytes` / nested compound / array
  fields (those leaves don't retire yet), stores directly inside a
  `run()`-loop (no activation boundary — pending retires never
  flush), and scratchless owners.

  **A `String` field replaced whole is store-latest** (GH #1490, step
  4). A `self.<f> = <String>` store retires the value it replaces
  (`lotus_str_assign_in_place`), and the field's next value reuses the
  block whatever its length: once a locus replaces a String field, the
  field's values take blocks from size classes of their own (16-byte
  steps to 128 bytes, then four classes per power of two, to 16 MiB),
  each block its class's whole capacity, recorded in the arena's
  capacity table so the retire knows the block's real size whatever
  value it last held; the activation-boundary flush files the block on
  its class's list, and the next value of that class takes it. A
  field's memory is bounded by its largest value (times the replaces one
  activation leaves pending), however its length varies. A struct
  replaced whole (the flip above) clones its top-level `String` fields
  into the same field blocks, so its "flat" holds at any lengths too.
  The survey models the store as it models that struct replace: a
  concatenation that is the whole new value of a `String` field of
  `self`, proven to carry nothing of that field (a replace, not an
  append), is `retired_store`, so invoked unboundedly from a frame with
  an activation boundary it is not reported; directly in a `run()` loop
  or a scratchless frame, and as an append, it is. Independence is
  proven by provenance, never assumed: the walk tracks which fields of
  `self` every binding may carry — what it was bound with and every
  write into it (whole, or through a field or an element), and, for a
  binding a loop writes, what every iteration writes into it (replayed
  to a fixpoint, since a later iteration's write reaches an earlier
  read) — and a value carries what its operands carry: a read of
  `self.<f>` carries `f`, a free fn's or a builtin's call what its
  arguments carry (it reaches `self` only through them), a method of
  another receiver its receiver's and arguments', an `if` whose arms
  are values one of its arms'. A method of `self`, `self` itself, a
  call through a local, a `match`, an arm or block with statements in
  it, and any form the walk does not follow may carry every field.
  A parameter carries what its callers pass, over every call the
  survey sees, to a fixpoint (a value passed down a chain of calls
  keeps what it carries): from a call on `self`, what the argument
  carries (the same instance); from a call on any other receiver,
  every field when the argument carries anything of the caller's
  `self` (the receiver may be the same instance); a call the survey
  cannot resolve passing such an argument makes every method of that
  name, or (through a function value) every free fn, carry every
  field. A parameter a call leaves takes its default, which Hale
  evaluates where the call is written. A default reads only constants
  and the module's items (`spec/types.md` § Locus params), so it
  carries nothing of the caller's `self`. A call resolved only after the walk (an interface's
  conformer, a function value) leaves its defaults unknown, and they
  carry every field. A struct or locus literal's left fields likewise
  take their defaults where the literal is written. A parameter no call
  passes — a bus handler's message, a hook's argument — carries
  nothing, except that a locus publishing what it carries of its own
  `self` may be its own subscriber: every handler of that locus
  receives what the payload carries. Which subscription a publish
  reaches is not judged at all — not by subject (wildcards: `t.**`
  takes `t.next`; a transport's own pattern dialect; topics declared
  over subjects; computed subjects) and not by type (a transparent
  alias, `type Message = Tick`, names the same type). A locus none of
  whose publishes carries anything of its own fields keeps its
  handlers' messages fresh, and a message from another locus is taken
  as fresh. So `let previous = self.log; self.log = previous + "x"`,
  `self.log = self.previous() + "x"`, `self.log = wrap(self.log) +
  "x"` and `fn append(p: String) { self.log = p + "x"; }` called as
  `self.append(self.log)` are appends and reported, as `self.log =
  self.log + "x"` is; a value built from a handler's message, other
  fields, `to_string`, a free fn of those, or a parameter every caller
  passes such a value is a replace. The same rule judges a concatenation that is a whole field
  of a struct replaced whole, against the struct's field of `self`. Measured (`alloc_model_rss.rs`): 1M replaces in a method at
  lengths 6–55 stay at the 4.7 MB floor of near-constant lengths
  (before: 35.7 MB), a one-`String`-field struct at lengths 6–55 the
  same (before: 36 MB), values climbing to ~1 KB over 200k replaces the
  same; a bus handler, 500k messages at lengths 6–55, 5.1 MB (before:
  20.9 MB). A field's first values, before its locus's first replace,
  and a value above 16 MiB take exact-size blocks through the general
  freelist and are retired at their length, as before.
- **Resource-budget tracking (item 5)** — fully shipped, opt-in. A static
  **count** of pinned threads / cooperative pools / bus subjects /
  fd-acquisition sites (fd-opening calls *and* held-fd `Listener` /
  `Stream` instantiations) via `hale check --dump-resource-budget`; a **CI
  ceiling gate** `--check-resource-budget <file.toml>` (fails the build
  when a count exceeds a declared ceiling); and **fd-leak detection**
  `--warn-resource-leak` (an fd-acquiring call whose result is stored
  resident in an unbounded context). See `notes/resource-budgets.md`.
  The fd-opening calls are `std::io::file::open`, `std::io::tcp`'s
  `connect`, `connect_wait`, `connect_within`, `listen_socket` and
  `accept_one` (and the
  last two's `__` primitives), and `std::io::unix`'s `connect`,
  `connect_wait` and `listen_socket`; the tcp `connect_wait` was
  missing until F.40 phase 4, S5, so a program that calls it counts one
  more site per call.

  The budget counts the resource, not the declaration that asks for it,
  and reads the threads and pools from the placement table (F.40 phase
  3, P1):

  - **OS threads** (`pinned_threads`) are the threads placement spawns,
    partitioned by the scope that creates each. A pinned anchor of the
    deployed root (a root field placed `pinned`, one per replica, so
    `replicas = K` is K) counts once per live occurrence of the
    construction that builds it: its count in one construction times
    that construction's bound, summed over the root's constructions.
    The alternatives of one choice take their maximum (one construction
    takes one), and replica rows are counted once, never multiplied by
    K again. A construction with no static bound (a root built in a
    loop, by a fn called in a loop, or by a recursive fn) makes the
    count **uncertain**, with the reason; an uncertain count is within
    no declared ceiling, and the gate fails with that reason. An
    adapter of the root's `bindings { }` is one thread, counted once
    whatever the root's bound. A nested instance runs on its anchor's
    thread and adds none. Only the deployed root's rows count: an
    imported `main`, which lowering does not deploy, costs nothing.
  - **Cooperative pools** (`cooperative_pools`) are worker pools: one per
    named pool however many instances it holds, and an affinity is a
    property of its pool, never a thread. `main` is the program's own
    thread and never a pool, whether or not a program spells
    `pool = main`; the dump shows it on a line of its own.
  - **Not counted:** a transport binding's reader thread and the serve
    thread a stdlib transport's birth spawns are not placement facts.
    The dump names them on a line of its own, with the root's transport
    bindings counted, and never folds them into the thread total, which
    is no bound on all of a process's threads.

  The ceiling file is TOML; every key is optional (an absent key leaves
  that resource unconstrained, an unknown key is an error):

  ```toml
  pinned_threads    = 4
  cooperative_pools = 2
  bus_subjects      = 16
  fd_open_sites     = 8
  ```
- **Closure-assertion lifting (item 3)** — scoped, deliberately parked.
  The tractable case (constant assertions) is already handled: typecheck
  rejects any closure whose assertion observes no runtime-varying value
  (pure literals *or* const arithmetic), so there are no constant closures
  to lift. The only liftable closures are ones provable from producer
  arithmetic (symbolic execution) — low-leverage for a niche feature, not
  built. Closures still verify their (runtime-observing) invariants at
  *runtime*. See `notes/closure-lifting.md`.

The item-1 whole-program survey and the hot-path lint are advisory
(warnings; the hot-path lint's only when asked for, `hale verify` or
`hale check --warn-hot-path`). The one build-failing *allocation* gate is opt-in:
`@budget(alloc_per_call = N)` on a fn — you ask for the ceiling, and a
violation is a hard error. fd and thread bounds remain advisory / CI-gated
(item 5), not automatic build failures.

Item 2 (race-completeness for substrate primitives) is a *substrate*
quality bar, not a user-facing check: it model-checks the runtime's own
concurrent primitives under all C11 interleavings with GenMC, run as a
standing CI gate (the `genmc` job). Every substrate primitive with a
cross-thread synchronization surface is now modeled: the lockfree
hashmap's enter/drain/grow protocol, the pinned-locus mailbox monitor,
the cooperative-pool bus queue's conditional lock, and the arena
subregion-slot freelist lock. (The per-thread chunk pool needs no model
— it is `__thread`, with no cross-thread access.) See `verification/`.

## Decorator stacks (GH #723)

A fn's decorators are a LIST, not a slot. The **identity** decorators —
`@ffi(...)`, `@export` — say what the declaration is, and each is
exclusive with the other. The **contract** decorators — `@unbounded`,
`@bounded_by(<name>)`, `@hot`, `@budget(...)`, and the effect assertions (`@effects(...)` and
its `@no_*` sugar) — say what it promises, and *all of them stack, in
any order*:

```hale
@unbounded @no_syscall               fn absorb(log: Lines, l: String) { … }
@no_syscall @unbounded               fn absorb(log: Lines, l: String) { … }   // same thing
@no_block @deterministic @unbounded @budget(alloc_per_call = 4)
                                     fn label(n: Int) -> String { … }
```

Order carries no meaning: a stack is a set of contracts over one fn,
each checked by its own analysis. `@unbounded` suppressing the
allocation advisory and `@no_syscall` proving no reachable syscall are
independent claims, and a fn that accumulates deliberately while
promising it touches nothing outside its arena needs to state both.
(Before #723 each decorator parsed the `fn` itself, so a second one was
a *syntax* error — which forced the workaround of wrapping
`@unbounded` methods in a free `@no_syscall` fn purely to carry the
second contract.)

A **lifecycle hook** is the exception: `@unbounded run { … }` or
`@bounded_by(<name>) run { … }`, once, and nothing else (a repeat or
the pair is a parse error there, since a hook keeps no decorator list). A hook is one-shot, so a per-call ceiling has no calls to
divide by, and it is not a fn a caller asserts over. Put the other
contracts on a `fn` the hook calls.

What a stack cannot do is contradict itself. These shapes are **errors at
check time, reported at the decorator** (not parse errors — the
declaration is well-formed, its meaning is not):

- **The same contract decorator twice.** The second is either redundant
  or silently overrides the first, and either way the author wrote
  something they did not mean. The general `@effects(...)` is exempt: it
  is a set of clauses (`none:` / `publish:` / `is:` / …) and two of them
  compose, where a bare flag can only repeat itself. (A repeated
  *dimension* inside one `@budget(...)` is rejected in the same spirit.)
- **`@unbounded` against a contract that forbids allocation.** Every
  conflicting pair is this one pair in three spellings: `@hot` (which
  promotes the very advisory `@unbounded` silences to a hard error), an
  assertion that forbids the `alloc` class (`@effects(none: {alloc})`,
  or an `@effects(only: {…})` that leaves `alloc` out — a closed set
  forbids what it omits), and `@budget(alloc_per_call = 0)`, the
  zero-allocation certificate. Each says there is no allocation to
  acknowledge; `@unbounded` says there is one and it is deliberate. A
  decorator that contradicts its neighbour cannot be enforced, and both
  together describe no program. `@bounded_by(<name>)` silences what
  `@unbounded` silences, so it meets the same three, reported under its
  own spelling.
- **`@bounded_by(<name>)` beside `@unbounded`** (GH #1490). Both silence
  the same warnings and they say opposite things about the growth: the
  one names the input that bounds it, the other says it is not yet
  understood. Reported at the `@bounded_by`: keep it when the bound is
  known, `@unbounded` while it is not.

A per-call ceiling **above** zero is not a contradiction:
`@budget(alloc_per_call = 2) @unbounded` reads "at most two allocations
per call, and their aggregate growth is intended" — a cache insert per
call is exactly that shape. The two decorators measure different
things (per call vs. in aggregate), which is why only the zero case
collides.

### Structural kernel proof requests

`--plan-structural INPUT... -o OUTPUT` streams scoped kernel graphs.
Repeated root names are errors, including across files. Every theorem
contributes one request. Definition bodies and original proof edges
are unavailable to proof construction. Every input occurrence is
checked against its syntax node and context before plan generation.
An annotation failure has no proposed proof. The planner walks
dependent products and lets by occurrence, retaining the entire
statement syntax DAG in the request. A fully applied Lean equality
permits a reflexivity attempt in the equality's own universe.

The structural verifier is separate from the index verifier. It
decodes graph data, checks postorder, level declarations, scope and
module ownership, and requires the reconstructed type to be the same
kernel expression as the original theorem type after erasing metadata.
It uses the pinned environment for definitional equality. It interprets
only fixed instructions. An introduction preserves the exact type,
binder information and de Bruijn depth. A let retains its definition.
Reflexivity applies `Eq.refl` to the original type and left operand.
A successful term must be closed except for declared level parameters,
free of unsafe and sorry references and the target theorem itself.
A reflexivity step adds only the reflexivity constructor. No source theorem
proof or proof-dependency relation supplies a step. A theorem constant
already inside the statement can occur in the copied arguments. Such
references are reported separately.

The kernel checks a fresh theorem declaration with the original
universe parameters, decoded type and generated term. Each check
uses the immutable imported environment and discards the extension.
A per-attempt limit of 200,000 raw kernel heartbeats and 2,048
recursion levels bounds conversion. Earlier attempts cannot consume
that allowance. Reordering requests preserves each declaration's verdict.
Type mismatch, exhausted heartbeats and exhausted recursion have distinct
reports. Other kernel failures abort replay. No failure proves the negation.
Evidence consists of the statement and the accepted instruction with
a separate theorem inventory. Replay reconstructs and rechecks every
term using the verifier from the trusted checkout. Removing a theorem
from the evidence without updating the inventory fails.

### Local structural deductions

In addition to the reflexivity attempt, the compiler assigns a key
to each occurrence. A bound variable uses its introducing context,
an application uses its ordered operand keys, and other open syntax
retains its context. A repeated de Bruijn distance in different
telescopes does not identify binders. Opaque heads need no domain
interpretation. The deduction interface takes these local identities
and the slots of proposition-valued binders. It has no declaration
names or access to theorem bodies.

The planner can discharge a hypothesis, project a conjunction,
introduce a conjunction, equivalence, implication or disjunction, use
a false premise, and construct truth. It searches a graph of local
equalities in breadth-first binder order, recording slot and direction
for each edge. Each path uses one scoped equality operator, including
its universe and carrier. Congruence applies one common unary function to an
equality path. A budget of 8,192 local work units and 32 levels bounds
each search. Entering a goal and visiting an equality vertex each
charge one unit plus the current number of slots.

All steps are proposals until replay. In reverse order of binding,
the verifier resolves each slot to a de Bruijn variable, retaining
lets, types and data parameters. Only hypothesis slots may supply a
local proof. Replay allows at most two attempts, each with at most
8,192 instruction nodes and path edges combined and depth 32. It checks the endpoints, carrier and
universe of each equality path. It constructs the corresponding
eliminations with Eq.ndrec, including the motive for congruence.
The only additional primitives are equality, its eliminator, the
logical constructors and the false eliminator. Projections use kernel
projection expressions. No trusted statement extension persists
between candidates. The same kernel declaration check and exact source
comparison apply to every result.

When the local search cannot close a logical connective, a second
pass under the same work budget may propose reflexivity at equality
leaves and the identity in both directions of an equivalence. In each
direction the identity refers to that direction's newly introduced
slot. These proposals allow different syntax for convertible terms.
The entire enclosing term must pass the original kernel check.
A failed subterm gives no credit for the enclosing statement.
