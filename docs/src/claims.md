# Claims & Compiler-Generated Proofs

While [effect contracts](./effects.md) check one function or locus at a time, **claims** state laws across an assembled program—its call and bus topology, its state transitions, and the values its functions and services compute. Declared in ordinary Hale inside a `claims { }` block on `main locus`, at the top level of a library seed, or in a reusable [constitution](./constitutions.md), claims are checked statically by `hale check` and `hale verify` over the [Application Model](./the-model.md) with zero runtime overhead and zero handwritten proof scripts.

```hale,refused
type Task { id: Int; }
type Metric { n: Int; }
topic Tasks   { payload: Task; }
topic Metrics { payload: Metric; }

locus DeltaTriage {
    params { seen: Int = 0; }
    bus { subscribe Tasks as on_task; publish Metrics; }
    fn on_task(t: Task) {
        self.seen = self.seen + 1;
        Metrics <- Metric { n: t.id };
    }
}

locus GammaResearch {
    params { total: Int = 0; }
    bus { subscribe Metrics as on_metric; }
    fn on_metric(m: Metric) { self.total = self.total + m.n; }
}

group delta_wing = { DeltaTriage };
group gamma_wing = { GammaResearch };

main locus Org {
    params {
        triage: DeltaTriage = DeltaTriage { };
        research: GammaResearch = GammaResearch { };
    }
    claims {
        iso_dg: forbid reaches(delta_wing, gamma_wing);
    }
}

fn main() { Org { }; }
```

When a claim is violated, the compiler rejects the build and prints a concrete **witness** or **counterexample** in your source identifiers:

```text
claim `iso_dg` violated: `delta_wing` reaches `gamma_wing` —
witness: `DeltaTriage::on_task` -(publishes "Metrics")-> `GammaResearch::on_metric`
```

For the workflow of stating laws before implementation, see [Claim-Driven Development in Hale](https://hale-lang.org/articles/claim-driven-development-in-hale/) and the [Verification Guide](./verification.md).

---

## 1. Syntax Cheat Sheet

### Vocabulary Declarations

| Declaration | Syntax | Meaning |
|---|---|---|
| **Group** | `group g = { LocusA, fn_b, lib::Item, lib::*, role R, std::log::* } [may_be_empty];` | Names a set of loci, free functions, imported members, API role handlers, or Hale-source stdlib modules. |
| **Set Difference** | `group g = program except { cli_commands, main };` | Subtracts declared members or groups from `program` or another non-difference group (also usable inline as a claim operand). |
| **Built-in `program`** | `program` *(no declaration needed)* | Implicitly selects every locus and free function declared in the closing entrypoint's own seed (excluding imports). |
| **Domain & Effect Family** | `domain wing = { delta, gamma };`<br>`effect knowledge(wing);` | Expands a closed domain into indexed atomic effect classes (`knowledge(delta)`, `knowledge(gamma)`) and wildcard `knowledge(*)`. |

### Architecture, Data-Flow, and Temporal Sentences (`claims { <name>: <sentence>; }`)

| Family | Sentence Syntax | What It Proves |
|---|---|---|
| **Reachability Prohibition** | `forbid reaches(SRC, DST) [via { calls, bus }] [during <phase>] [avoiding <gate>];` | No path in `via` connects `SRC` (optionally restricted to `<phase>`) to group or `effects(C)` `DST` without passing through `<gate>`. |
| **Direct Boundary Allowlist** | `only edges A -> B { publish T; subscribe U; };` | Every direct edge from `A` into `B` is a bus edge on a listed topic (direct call edges are never allowed). |
| **Capability Budget** | `bound C <= N on paths from G;` | Every call + bus path from `G` invokes carriers of user effect `C` (or `secret_use`) at most `N` times. |
| **Wiring & Sealing** | `require subscribes(some G, topic T);`<br>`require publishes(some G, topic T);`<br>`require sealed(all G);` | At least one locus in `G` declares the subscription/publication; every locus in `G` carries `@sealed`. |
| **Loopback & Attribution** | `require listens(all G, loopback);`<br>`require attributed(all C);` | Every listener built by `G` binds a constant loopback/Unix address; every direct carrier of built-in effect `C` declares a user `@effects(is: {...})` purpose. |
| **Construction & Explicit Flow** | `forbid builds(G, T { f, ... });`<br>`forbid flows(T[.f], args(G \| std::m::*));` | `G` transitively constructs/assigns no named field of `T`; no value explicitly data-dependent on `T` or `T.f` reaches an argument/receiver of `G`. |
| **Domain Separation** | `require separate_domains(all G1, all G2);` | Arranged locus instances in `G1` execute on disjoint thread pools / pinned cores from `G2`. |
| **Lossless Routing** | `require no_silent_loss(topic T \| all G);` | No route boundary silently drops messages (`swallow`, `drop_old`, `drop_new`, `or discard`, binding `drop`). |
| **Coverage & Cardinality** | `cover topic in seed(alias): subscribed_by(some G);`<br>`cover keys(topic T [in LO..=HI]): delivered_to(exactly_one G);`<br>`count (publishers \| subscribers)(topic T) (== \| <= \| >=) N;` | Every topic in `alias` has a subscriber in `G`; every permitted key reaches one arranged subscriber in `G`; distinct publisher/subscriber locus count meets `N`. |
| **Temporal, Progress & Conservation** | `require always(P) [invariant Q];`<br>`require before(e1, e2) [invariant Q];`<br>`forbid concurrent(e1, e2) [invariant Q];`<br>`require eventually(P) under fair(G) decreases V;`<br>`require conserves(C) across G;` | Over the transition system `Sys`: inductive count safety (`P`), event ordering, non-concurrency, fair convergence via ranking `V`, and count conservation across `G`. |
| **Constitution Adoption** | `adopt ConstitutionName;` | Includes all laws from `ConstitutionName` and its `extends` ancestors. |

### Functional, Stateful, Protocol, and Resource Sentences

| Family | Sentence Syntax | What It Proves |
|---|---|---|
| **Postconditions** | `require ensures(all G, expr);` | Every function or locus method in `G` satisfies `expr` over universally quantified inputs, `old(...)` pre-state, and `result`. |
| **Named & Standalone Theorems** | `require theorem(all G, predicate_fn);`<br>`require theorem(forall(s: Nat, b: Fin<s>, ...));` | Pure Hale `Bool` predicate holds on `(inputs..., result)` for every member of `G`, or standalone mathematical law over `Nat` / `Fin<s>` holds. |
| **Refinement & Equivalence** | `require refines(all G, spec_fn);`<br>`require equivalent(G1, G2);` | Every member of `G` produces the exact value/structural result of `spec_fn` on all inputs; singleton groups `G1` and `G2` agree positionally. |
| **Noninterference** | `require noninterference(all G, secret_param);` | Varying `secret_param` while holding other arguments fixed never changes the return value. |
| **State Invariants & Linearizability** | `require invariant(all G, expr);`<br>`require preserves(all G, expr);`<br>`require linearizable(all G, spec_fn);` | `expr` holds at construction and after every write (with automatic supporting-invariant strengthening); two-state `expr` holds across updates; serialized updates match `spec_fn` in commit order. |
| **Keyed Session Delivery** | `require exactly_once(topic Req, topic Rep, key [, session]);` | Every finite interleaving of deliveries, retries, refusals, and lost acknowledgements publishes at most one `Rep` per `key` (and one on completion) within a live worker `session` (or across restarts when `, session` is omitted). |
| **Termination, Non-Blocking & Timing** | `require terminates(all G);`<br>`require deadlock_free(all G);`<br>`require constant_time(all G, param);`<br>`require step_bound(all G, N);`<br>`require deadline(all G, T ns, cost(step_ns, sched_ns));` | Ranking-based loop/recursion termination + fixed-array `[Int; N]` bounds safety; closed non-blocking call graph; secret-independent control/address trace; operation/instruction count `<= N`; latency `<= T ns` under explicit `cost(...)`. |

---

## 2. Vocabulary: `group`, `except`, `role`, and `domain`

### `group` — Naming Program Slices

```hale,fragment
group delta_wing   = { delta::*, DeltaStore, helper_fn };
group probes       = { } may_be_empty;
group cli_commands = { print_token };
group server_path  = program except { cli_commands, main };
```

| Member Form | Resolution Semantics |
|---|---|
| `Name` | Locus or free function in the current seed (includes both if a locus and free fn share `Name`). |
| `alias::Name` / `alias::*` | Imported declaration, or every locus and free fn in seed `alias` (trailing single-level glob only; types/topics/consts ignored). |
| `role R` | Every `api` surface handler method callable by a principal holding `R` (see [Role groups](#role-groups)). |
| `std::m::*` | Every locus and free fn in stdlib module `std::m` (valid only as a `forbid reaches` target, `avoiding` gate, or `forbid flows(..., args(std::m::*))` sink; native-lowered `std::math` is refused). |
| `program` *(built-in)* | Every locus and free fn in the closing entrypoint's own seed (excluding imports). |

Claims evaluate at **function granularity**: naming a locus projects to all of its member `fn`s and lifecycle hooks (`birth`, `accept`, `release`, `run`, `drain`, `dissolve`). To prevent typos or dead rules from passing vacuously, `hale check` rejects unknown identifiers, empty groups lacking `may_be_empty`, unused roles lacking `may_be_empty`, and non-empty groups projecting to zero executable functions on reachability/boundary/budget endpoints.

### Set Differences (`except`)

A group can subtract members or declared groups from `program` or another non-difference group (`group server_path = program except { cli_commands, main };`), or inline at a claim operand (`forbid reaches(program except { cli_commands, main }, effects(stdio));`):

- Every exclusion must exist in the base (`exclusion 'x': it is not a member of 'program'` fails closed on stale exclusions; overlapping exclusions are allowed).
- Excluding a locus removes all of its methods; excluding a role group removes only those handler methods while keeping remaining locus methods intact.
- Differences cannot chain (`A except B` where `A` is itself a difference is refused—fold exclusions into one list), cannot use `std::m::*`, and cannot subtract a bare `role R` token directly (wrap `role R` in a group first).
- Differences travel lexically with the seed that declares them. In the Lean package ([Linked Preservation & Lean Replay](./claims-as-theorems.md)), each difference becomes a `groupDefs` row verified by `groups_defined` before any claim over it is checked.

### Role groups

While `requires: [reader]` on an `api` surface row enforces authorization at the transport boundary, `role <name>` lets you prove what internal paths an authorized caller can trigger:

```hale
role reader;
role editor includes reader;

type Change { what: String; }
type Query { n: Int; }
topic TodoChanged { payload: Change; }

locus Todos {
    params { n: Int = 0; }
    bus { publish TodoChanged; }
    fn add(q: Query) -> Int {
        self.n = self.n + q.n;
        TodoChanged <- Change { what: "added" };
        return self.n;
    }
    fn list(q: Query) -> Int { return self.n; }
}

locus Feed {
    params { seen: Int = 0; }
    bus { subscribe TodoChanged as on_change; }
    fn on_change(c: Change) { self.seen = self.seen + 1; }
}

api Todo {
    rpc Todos::add requires: [editor];
    rpc Todos::list requires: [reader];
}

group read_side = { role reader };
group changes   = { Feed };

main locus App {
    params { todos: Todos = Todos { }; feed: Feed = Feed { }; }
    claims {
        a_reader_publishes_nothing: forbid reaches(read_side, changes);
    }
}
fn main() { App { }; }
```

Because `editor includes reader`, `role editor` selects both `Todos::add` and `Todos::list`, whereas `role reader` selects only `Todos::list` (plus any surface row with `requires: []`).

<a id="domain-and-effect-families--the-data-plane-vocabulary"></a>

### `domain` and Effect Families — the Data-Plane Vocabulary

```hale,fragment
domain wing = { delta, gamma };
effect llm;
effect knowledge(wing);

@effects(is: {knowledge(delta)})
fn read_delta(key: String) -> String { return key; }
```

`domain <name> = { ... };` (declared above any `effect` referencing it; up to 54 total user atomic effect classes) interns an atomic class per member (`knowledge(delta)`, `knowledge(gamma)`) plus wildcard `knowledge(*)`. Indexed classes work in `@effects`, `effects(...)` claim targets, `bound`, and `@budget`, and adding a new domain member automatically excludes it from existing `@effects(only: {...})` allowlists.

### World-Tier vs. Library-Tier Placement

1. **World Tier (`main locus`):** Evaluates over the closed application graph. Multiple `claims { }` blocks on `main locus` concatenate; claim names must be unique across the seed.
2. **Library Tier (top-level `claims { }` in a seed without `main locus`):** Checked standalone on `hale check lib/pay` and **re-evaluated over the merged application graph** whenever an application imports `lib/pay as pay` (see [Library-Tier Claims](#library-tier-claims)).

---

## 3. Architecture, Data-Flow, and Temporal Claims

### Reachability, Mandatory Interposition, Boundaries, and Capability Budgets

```hale,fragment
iso:        forbid reaches(delta_wing, gamma_wing);
calls_only: forbid reaches(delta_wing, gamma_wing) via { calls };
quiet_boot: forbid reaches(positions, effects(llm)) during birth;
logs_only:  forbid reaches(program, effects(stdio)) avoiding std::log::*;
grant:      only edges gamma_wing -> delta_wing { publish t::ResearchDigest; };
one_call:   bound llm <= 1 on paths from positions;
```

- **`forbid reaches(SRC, DST)`**: `SRC` is a group; `DST` is a group or `effects(<class>)` (including `client(Surface)` / `client(*)`). Overlapping `SRC` and `DST` violates immediately at length zero.
  - `via { calls, bus }` (default: both) selects direct/dispatched/locus-build calls, bus topic/wildcard hops (including bound transport adapters), or both.
  - `during <phase>` restricts `SRC` roots to a lifecycle hook (`birth`, `accept`, `release`, `run`, `drain`, `dissolve`) or method name.
  - `avoiding <gate>` removes `<gate>` (disjoint from `SRC` and `DST`) before walking, proving mandatory interposition (every path from `SRC` to `DST` traverses `<gate>`).
- **`only edges A -> B { publish T; subscribe U; }`**: Allows only direct bus edges on the named topics from `A` to `B`. Direct function/method calls and raw literal/wildcard publishes without a declared topic always violate or fail closed.
- **`bound C <= N on paths from G`**: Sums invocations of user effect `C` (or `secret_use`) across sequential call trees and bus hops from `G`. Any carrier inside a loop, recursion, or unresolved call/publish is unbounded and violates any finite `N` (loops reaching zero carriers contribute `0`). For single-function built-in ceilings (`alloc_per_call`, `stack_bytes`, `block_points`, `publish`, `fanout`), use [`@budget`](./effects.md#quantitative-budgets-budget).

### Wiring, Sealing, Loopback, Construction, and Data-Flow Claims

```hale,fragment
wired:      require subscribes(some delta_wing, topic t::Tasks);
confined:   require sealed(all vaults);
local_api:  require listens(all program except { node_api, main }, loopback);
attributed: require attributed(all syscall);
no_cred:    forbid builds(hosted_fetch, std::http::BodyReader { bearer });
no_secret:  forbid flows(Credential, args(std::log::*));
no_prompt:  forbid flows(Request.prompt, args(stream_publish));
isolate_io: require separate_domains(all workers, all gateways);
```

- **`require listens(all G, loopback)`**: Certifies that every HTTP, TCP, UDP, or `api::serve` listener built by `G` binds a compile-time literal or `const` loopback address (`127.0.0.0/8`, `::1`, `localhost`, or Unix socket path; stdlib defaults `127.0.0.1` for HTTP/TCP and `0.0.0.0` for UDP apply when omitted). Runtime-configured addresses (`self.host`) report `uncertified`.
- **`forbid builds(G, T { f, ... })`**: Walks `G`'s transitive call and locus-construction graph (including un-overridden `params` and record defaults) and rejects any literal `T { f: ... }` or typed field write `x.f = ...`. Opaque stdlib interiors setting `f` (such as `SseReader` forwarding `bearer` to `BodyReader`) or untyped receivers report `uncertified`.
- **`forbid flows(T[.f], args(G | std::m::*))`**: Tracks explicit intra- and inter-procedural data dependence (through `let`, operators, string formatting, struct fields, stdlib calls, and callee return summaries) from reads of `T.f` or values holding `T` into arguments or receivers of `G`. Values stored into locus fields, published on the bus, kept in `@form` collections, or passed to indirect calls report `uncertified`; control-flow/timing channels are out of scope.
- **`require separate_domains(all G1, all G2)`**: Verifies that arranged instances of `G1` and `G2` execute on distinct cooperative pools or pinned replica threads (children without placement inherit their parent's domain; empty or zero-instance groups are `invalid`).

### Lossless Routing (`require no_silent_loss`), Coverage, and Cardinality

`require no_silent_loss(topic T)` (or `all G`) verifies that no boundary on the route silently drops messages: keyed topics must use `on_unmatched: fail` or `fallback` (with `where key == _`) instead of default `swallow`; subscribers cannot use `bounded(N, drop_old | drop_new)`; sends cannot use `or discard` (custom inline `or` handlers and non-`or wait` `connect` bindings report `uncertified`); and external bindings cannot use `drop`:

```hale,refused
type Payment { account: Int = 0; cents: Int = 0; }
topic Payments { payload: Payment; subject: "payments"; keyed_by account; }

locus Ledger {
    params { booked: Int = 0; }
    bus { subscribe Payments as on_payment bounded(64, drop_old) where key == 1; }
    fn on_payment(p: Payment) { self.booked = self.booked + p.cents; }
}
locus Gateway {
    bus { publish Payments; }
    fn pay(account: Int, cents: Int) { Payments <- Payment { account: account, cents: cents }; }
}
group money = { Ledger, Gateway };

main locus App {
    params { ledger: Ledger = Ledger { }; gate: Gateway = Gateway { }; }
    claims { payments_arrive: require no_silent_loss(topic Payments); }
    run() { self.gate.pay(1, 500); }
}
fn main() { App { }; }
```

`cover topic in seed(alias): subscribed_by(some G);` ensures every topic in `alias` has a subscriber in `G`. `count publishers(topic T) == 1;` (or `subscribers`, with `==`, `<=`, `>=`) counts distinct declared loci (use `fleet locus` for multi-binary replica counts). `cover keys` proves exact shard partitioning without gaps or overlaps within `G`:

```hale,refused
type Order { shard: Int = 0; qty: Int = 0; }
topic Orders { payload: Order; subject: "orders"; keyed_by shard; }

locus Worker {
    params { seen: Int = 0; }
    bus { subscribe Orders as on_order where key == replica; }
    fn on_order(o: Order) { self.seen = self.seen + o.qty; }
}
group workers = { Worker };

main locus App {
    params { w: Worker = Worker { }; }
    placement { w: pinned(cores = 0..4, replicas = 4); }
    bus { publish Orders; }
    claims {
        one_worker: cover keys(topic Orders in 0..=5): delivered_to(exactly_one workers);
    }
    run() { Orders <- Order { shard: 1, qty: 2 }; }
}
fn main() { App { }; }
```

Here `replicas = 4` covers `0..=3`, so `0..=5` fails with `uncovered: no registration of 'workers' receives keys 4..=5`. Dynamic filters (`where key == self.id`), dynamically spawned subscribers, or omitted intervals without static publish keys report `uncertified`; unkeyed topics or non-`Int` interval keys report `invalid`.

### Temporal, Progress, and Conservation Claims

```hale,fragment
answered: require always(published(topic Replies) <= delivered(topic Requests at server))
    invariant published(topic Replies) + sending(topic Replies) <= delivered(topic Requests at server);
ordered:  require before(birth(client), birth(server));
apart:    forbid concurrent(deliver(topic Requests at server), birth(client))
    invariant pending(topic Requests at server) + delivered(topic Requests at server)
        + sending(topic Requests) <= born(client);
drained:  require eventually(pending(topic Work at relay) == 0) under fair(relay)
    decreases tokens(topic Work);
kept:     require conserves(tokens(topic Work) + tokens(topic Done)) across relay;
```

Temporal laws evaluate over the transition system `Sys` ([Linked Preservation & Lean Replay](./claims-as-theorems.md#the-transition-system)) using linear count expressions (`published`, `pending`, `delivered`, `sending`, `tokens`, `born`, `ran`, `ended`) and event counters (`birth`, `publish`, `deliver`, `run`, `teardown`). Safety claims check an explicit `invariant Q` (or `P` itself) at zero initialization and across every step, pinpointing the offending step if inductiveness fails. `eventually` checks a non-increasing ranking `V` lowered by fair `G` steps whenever `P` is false; `conserves` checks zero net delta across `G`. Loci may also narrow authority down the ownership tree with `principal operator holds reviewer;` and `@runs_under(reviewer)`.

### Library-Tier Claims

A seed without a `main locus` can state top-level `claims { }` over its own declarations (for example, `count subscribers(topic Charges) <= 1;`). Those claims check when building the library alone and re-check across the **entire merged application graph** in every binary that imports the library.

---

<a id="proof-requirements"></a>

## 4. Functional, Stateful, and Protocol Proof Claims

Functional, stateful, session, and timing claims share the exact same `group` vocabulary and `claims { }` blocks as topology claims. The compiler generates all certificates and proof terms automatically—fast word, range, invariant, and structural rules run during `hale verify`, while `--lean-derive` enables deeper algebraic normalization, guarded signed-word intervals, multi-stage structural induction, and forward/backward intermediate lemma synthesis.

### Pure Functions, Quantities, and Recursive Data (`ensures`, `theorem`, `refines`, `equivalent`, `noninterference`)

```hale
fn triple(x: Int) -> Int { return x * 3; }
fn scale(v: Int) -> Int { return v + v + v; }
group scales = { scale };
main locus Calibration {
    claims { agreed: require refines(all scales, triple); }
}
fn main() { Calibration { }; }
```

- **64-bit wrapping words & quantifiers (`values.hl`, `contracts.hl`, `ordinary.hl`):** Inputs are universally quantified over signed 64-bit `Int` (`BitVec 64` wrapping semantics). Postconditions can bind `result`, `old(x)`, `choose(cond, a, b)`, and `forall(k, implies(hyp, concl))`. `result + 1 > old(y)` is refuted by counterexample at `Int::MAX`, whereas guarded bounds (`0 <= b && b <= a => a - b <= a` in `diagnostics.hl`, `escrow_settlement.hl`) close with `--lean-derive` via no-underflow certificates (`HaleIR.Algebra`).
- **Quantities, ranges & rounding (`denominations.hl`, `spatial_telemetry.hl`, `quantized.hl`, `rounded_layer.hl`):** Refinement ranges (`Int { range: 0..10001; }`), unit quantities (`quantity Int in cent`), rounding conversions (`half_even` vs. `trunc`), and packed offset-binary dot products compose exact wrapping word identities with signed error-interval bounds (`[-6096, 6144]` across rounded channels in `rounded_layer.hl`).
- **Reusable & standalone theorems (`ordinary.hl`, `finite_positions.hl`, `positions.hl`):** `require theorem(all G, law_fn)` proves a pure Hale `fn(inputs..., result) -> Bool` universally. `require theorem(forall(s: Nat, b: Fin<s>, implies(b == b.rev(), exists(k: Nat, s == 2 * k + 1))))` proves standalone unbounded `Nat` / `Fin<s>` index propositions with `--lean-derive` (reported `uncertified` / `unchecked` without `--lean-derive`).
- **Recursive data & multi-stage codecs (`expression.hl`, `zlib.hl`, `sliding_window.hl`, `overlap_codec.hl`):** Over recursive algebraic data types, `require refines(all impls, spec)` generalizes accumulator/continuation arguments automatically (such as proving `execute(lower(e, k), s)` agrees with pushing `interpret(e)` onto `s` for all `Expr`, `Code`, and `Stack` in `expression.hl`) and synthesizes multi-hop intermediate bridge equations (`--lean-derive` in `ledger_stages.hl`, `zlib.hl`, `sliding_window.hl`, `overlap_codec.hl`).

### Locus State, Supporting Invariants, and Repository Retries (`invariant`, `preserves`, `linearizable`)

In `tests/lean/verification/delivery.hl`, the programmer writes one invariant on the final stage, and the compiler automatically infers and proves the supporting invariants `0 <= accepted` and `0 <= staged` across all constructors and writes:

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

- **Parent/child records, `bounded` lists & linearizability:** Paths reach nested records (`active.high >= active.last` in `record.hl`), direct child loci (`probe.peak` in `gauge.hl`, `store.present <= capacity` in `lease.hl`), and `bounded` list capacities/prefixes (`source.samples.count()` and `old(source.samples.at(0) or 0)` in `catalog.hl`, `lists.hl`). `require linearizable(all accounts, credit)` (`linear.hl`, `ledger.hl`) proves serialized commit histories match a sequential transition function.
- **Idempotent handlers, seams & lost acknowledgements (`settings.hl`, `store.hl`, `reservations.hl`):** On `@repo` methods marked `@idempotent`—and by automatic inference across ordinary callers and `seam` pipelines (`Panel::apply -> Panel::commit -> Register::install` in `settings.hl`)—the compiler proves immediate state repetition even when the retry reply changes (for example, returning the updated level `18` or `27` after a lost acknowledgement and private journal advance, or returning a `@conflict` error while preserving every receiver field via `failure_theorem`).

### Keyed Bus Sessions (`exactly_once`)

`require exactly_once(topic Requests, topic Replies, id, session)` (`session.hl`, `session_keys.hl`) proves over arbitrary finite key interleavings, retries, refusals, and lost acknowledgements that a live worker publishes zero replies before delivery and at most one reply per key on completion, without cross-key interference. Omitting `, session` asks for crash-recovery guarantees; if the deduplication marker lives in volatile locus memory, `hale verify` refutes the claim with an explicit counterexample (`deliver, lose acknowledgement, restart with the private ledger cleared, retry -> two replies`).

### Termination, Fixed-Array Bounds, Non-Blocking, and Cost Models

- **`terminates` & `[Int; N]` array bounds (`progress.hl`, `settlement.hl`, `berths.hl`, `weights.hl`):** Proves non-wrapping countdown rankings on loops/tail calls and verifies that every fixed-array load/store subscript stays within `0..N` (Hale performs no runtime bounds check on `[Int; N]`), including input-guarded overlapping dictionary copies (`if back < 1 || back > 4 { return -1; }`).
- **`deadlock_free`, `constant_time`, `step_bound`, `deadline` (`ordinary.hl`, `invoice.hl`):** `deadlock_free` requires a closed non-blocking call graph; `constant_time(all quotes, x)` verifies secret-independent branch/address traces on straight-line word code; `step_bound(all quotes, 64)` bounds expression/instruction counts; and `deadline(all quotes, 500 ns, cost(2, 10))` checks latency under explicit per-step and scheduling bounds (omitting required evidence—such as writing `deadline(all views, 250 ns)` without `cost(...)` in `obligations.hl`—fails closed naming the missing contract).

---

## 5. Verdicts, Call Resolution, and Open-Proof Diagnostics

### How Indirect Calls, Receivers, Interfaces, Literals, and Bindings Resolve

1. **Function values:** Direct local aliases (`let f = target; f()`) resolve exactly; function-typed parameters fan out conservatively to all matching function values (zero candidates -> `uncertified`).
2. **Receivers & interfaces:** Local/field/`self`/literal/`for`-slot receivers resolve to their static type; interface calls fan out across all closed-world structural conformers (narrowed to concrete initializers on fixed locus fields; quantitative bounds take the worst-case scenario maximum). Untypable receivers report `uncertified`.
3. **Locus literals & bound publishes:** Constructing `SomeLocus { }` walks its un-overridden `params` defaults, `birth`, `run`, `drain`, `dissolve`, and parent `accept`; publishing on a topic bound in `bindings { T: Adapter { }; }` walks into `Adapter::send`.

### Inspecting an Open Proof (`--json`)

When a valid proof requirement exceeds default fast-check limits or hits an unsupported operation, run `hale verify <seed> --json` (see `tests/lean/verification/diagnostics.hl`):

- `proof.kind` & `proof.obligation`: names the subgoal where proof generation stopped.
- `proof.assumptions` & `proof.budgets`: reports active path facts alongside configured vs. consumed/requested limits (such as `1024` fast algebra steps or `256` static `loop_iterations`).
- `proof.unsupported`: distinguishes unmodeled constructs (such as variable remainder divisors or data-dependent unguarded array subscripts) from budget exhaustion that `--lean-derive` can close.

### Diagnostics Summary

| Verdict | Common Triggers |
|---|---|
| `invalid` | `claims { }` outside `main locus` in an entrypoint seed; unknown group/topic/role/effect; duplicate group or claim name; empty group or unused role without `may_be_empty`; empty `during <phase>` projection; `avoiding <gate>` overlapping `SRC`/`DST`; `effects(...)` in `SRC`; built-in `@budget` dimension in `bound`. |
| `uncertified` | Indirect call with no candidates; untypable receiver; runtime-configured `listens` address; opaque stdlib interior in `forbid builds`; locus-state/bus/indirect-call sink in `forbid flows`; dynamic `where key == self.id` filter in `cover keys`; failed inductive invariant step in temporal `always`/`before`/`forbid concurrent`; open functional/inductive proof obligation. |
| `violated` | Minimal `->` / `-(publishes "...")->` path in `forbid reaches`; un-granted edge in `only edges`; path sum `> N` or loop carrier in `bound`; non-loopback literal in `listens`; silent drop policy in `no_silent_loss`; uncovered/overlapping key in `cover keys`; concrete input/schedule counterexample in `ensures`, `refines`, `invariant`, or `exactly_once`. |

---

<a id="one-law-many-entrypoints"></a>

## 6. Constitutions, Workspaces, and Topology Artifacts

### Reusable Constitutions (`constitution`, `extends`, `adopt`)

Declare shared laws once in a **[constitution](./constitutions.md)** and `adopt` them across multiple `main locus` entrypoints (`extends` is strictly additive union-only; diamond inheritance deduplicates automatically, and overriding an inherited claim name is a compile error):

```hale
type Settlement { n: Int; }
topic Settled { payload: Settlement; }

locus Billing {
    bus { publish Settled; }
    fn settle(n: Int) { Settled <- Settlement { n: n }; }
}
locus Ledger {
    params { total: Int = 0; }
    bus { subscribe Settled as on_settled; }
    fn on_settled(s: Settlement) { self.total = self.total + s.n; }
}
locus Research {
    params { notes: Int = 0; }
    fn note() { self.notes = self.notes + 1; }
}

group billing  = { Billing };
group research = { Research };

constitution Core {
    tenant_iso: forbid reaches(billing, research);
    one_writer: count publishers(topic Settled) == 1;
}

main locus App {
    params {
        b: Billing = Billing { };
        l: Ledger = Ledger { };
        r: Research = Research { };
    }
    claims {
        adopt Core;
        local_rule: require publishes(some billing, topic Settled);
    }
}
fn main() { App { }; }
```

### Binding a constitution to a deployment target

Bind environment-specific constitutions in `hale.toml` without editing source files, or check every seed in a repository with `--workspace`:

```toml
[claims]
base = "Core"                 # Enforced in every environment (or `no_base = true`)

[environments.dev]
constitution = "Dev"
entrypoints  = ["apps/prober", "apps/dashboard"]

[environments.prod]
constitution = "Prod"         # Or `source_only = true`
entrypoints  = ["apps/prober"]
```

```sh
hale check apps/prober --env prod                  # Core + Prod
hale check --matrix                                # Every (entrypoint, environment) pair
hale check apps/prober --adopt std::law::Standard  # Ad-hoc structured-logging law
hale verify --workspace .                          # All seeds and *_test.hl files
```

### Topology Snapshots, Diagrams, and Semantic Diffs (`.hale.topology`)

Export and gate the verified model, derived effects, transition rows, and claim verdicts in CI (schema `1.26`, carrying both structural `shape_hash` and whole-document `artifact_digest`, plus `law.groups[*].fns`, `listens`, `builds`, `flows`, `sys`, `claims`, and `lowered` certificates):

```sh
hale check app --dump-topology=.hale.topology
hale check app --check-topology .hale.topology        # Exact model + law + spans gate
hale check app --check-topology-shape .hale.topology  # Structural shape_hash gate

hale topology graph .hale.topology --view system -o arch.svg   # Views: system|code|bus|claim|residue
hale topology graph .hale.topology --format mermaid --view claim --claim tenant_iso
hale model diff before.topology after.topology --text          # Classes: identical|source-only|contract|model-shape
```

---

## 7. Formal Grammar Summary

From [`spec/grammar.ebnf`](https://github.com/hale-lang/hale/blob/main/spec/grammar.ebnf) (all claim verbs and predicates are contextual keywords):

```text
group_decl         = "group" , IDENT , "=" , ( group_members [ "may_be_empty" ]
                   | IDENT , "except" , group_members ) , ";" ;
group_members      = "{" , [ group_member , { "," , group_member } , [ "," ] ] , "}" ;
group_member       = IDENT , { "::" , IDENT } , [ "::" , "*" ] | "role" , IDENT ;
domain_decl        = "domain" , IDENT , "=" , "{" , IDENT , { "," , IDENT } , [ "," ] , "}" , ";" ;
effect_family_decl = "effect" , IDENT , "(" , IDENT , ")" , ";" ;

claims_block       = "claims" , "{" , { IDENT , ":" , claim_form , ";" | "adopt" , type_path , ";" } , "}" ;
group_op           = IDENT , [ "except" , group_members ] ;

claim_form         = "forbid" , "reaches" , "(" , claim_set , "," , claim_set , ")" ,
                       { "via" , "{" , ( "calls" | "bus" ) , { "," , ( "calls" | "bus" ) } , "}"
                       | "during" , IDENT | "avoiding" , ( IDENT | std_glob ) }
                   | "forbid" , "builds" , "(" , group_op , "," , type_path , "{" , IDENT , { "," , IDENT } , "}" , ")"
                   | "forbid" , "flows" , "(" , type_path , [ "." , IDENT ] , "," , "args" , "(" , ( group_op | std_glob ) , ")" , ")"
                   | "forbid" , "concurrent" , "(" , event_expr , "," , event_expr , ")" , [ "invariant" , count_pred ]
                   | "only" , "edges" , group_op , "->" , group_op , "{" , { ( "publish" | "subscribe" ) , topic_ref , ";" } , "}"
                   | "bound" , effect_ref , "<=" , INT_LIT , "on" , "paths" , "from" , group_op
                   | "cover" , "topic" , "in" , "seed" , "(" , IDENT , ")" , ":" , "subscribed_by" , "(" , "some" , group_op , ")"
                   | "cover" , "keys" , "(" , "topic" , topic_ref , [ "in" , [ "-" ] , INT_LIT , "..=" , [ "-" ] , INT_LIT ] , ")" ,
                       ":" , "delivered_to" , "(" , "exactly_one" , group_op , ")"
                   | "count" , ( "publishers" | "subscribers" ) , "(" , "topic" , topic_ref , ")" , ( "==" | "<=" | ">=" ) , INT_LIT
                   | "require" , require_clause ;

require_clause     = ( "subscribes" | "publishes" ) , "(" , "some" , group_op , "," , "topic" , topic_ref , ")"
                   | "sealed" , "(" , "all" , group_op , ")"
                   | "listens" , "(" , "all" , group_op , "," , "loopback" , ")"
                   | "attributed" , "(" , "all" , effect_ref , ")"
                   | "separate_domains" , "(" , "all" , group_op , "," , "all" , group_op , ")"
                   | "no_silent_loss" , "(" , ( "topic" , topic_ref | "all" , group_op ) , ")"
                   | "always" , "(" , count_pred , ")" , [ "invariant" , count_pred ]
                   | "before" , "(" , event_expr , "," , event_expr , ")" , [ "invariant" , count_pred ]
                   | "eventually" , "(" , count_pred , ")" , "under" , "fair" , "(" , group_op , ")" , [ "decreases" , count_expr ] , [ "invariant" , count_pred ]
                   | "conserves" , "(" , count_expr , ")" , "across" , group_op , [ "invariant" , count_pred ]
                   | ( "ensures" | "invariant" | "preserves" ) , "(" , "all" , group_op , "," , expr , ")"
                   | "theorem" , "(" , ( "all" , group_op , "," , IDENT | expr ) , ")"
                   | ( "refines" | "linearizable" | "noninterference" | "constant_time" ) , "(" , "all" , group_op , "," , IDENT , ")"
                   | "equivalent" , "(" , group_op , "," , group_op , ")"
                   | ( "terminates" | "deadlock_free" ) , "(" , "all" , group_op , ")"
                   | "step_bound" , "(" , "all" , group_op , "," , INT_LIT , ")"
                   | "deadline" , "(" , "all" , group_op , "," , INT_LIT , "ns" , [ "," , "cost" , "(" , INT_LIT , "," , INT_LIT , ")" ] , ")"
                   | "exactly_once" , "(" , "topic" , topic_ref , "," , "topic" , topic_ref , "," , IDENT , [ "," , "session" ] , ")" ;
```

---

## Related Reference

- **Workflow & Coverage Overview**: [Verification Guide](./verification.md).
- **Program Model**: [The Application Model](./the-model.md).
- **Lean Export, Native/Wasm Preservation & Audits**: [Linked Preservation & Lean Replay](./claims-as-theorems.md).
- **Reusable Multi-Environment Claimsets**: [Constitutions](./constitutions.md) & [Multi-Binary Fleet Claims](./services/multi-binary.md#multi-binary-verification-fleet-locus).
