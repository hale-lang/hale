# Claims & the Law

While [effect contracts](./effects.md) verify what an individual function or locus may do, **claims** verify architectural invariants across an entire assembled program graph. Declared in a `claims { }` block on `main locus` (or in a library seed or reusable [constitution](./constitutions.md)), claims are evaluated statically by `hale check` as hard build errors and compile to zero runtime code.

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

When a claim fails, `hale check` rejects the build and prints a **witness**—the minimal call and bus path violating the invariant:

```text
claim `iso_dg` violated: `delta_wing` reaches `gamma_wing` —
witness: `DeltaTriage::on_task` -(publishes "Metrics")-> `GammaResearch::on_metric`
```

For the development workflow of writing architectural claims before implementation, see [Claim-Driven Development in Hale](https://hale-lang.org/articles/claim-driven-development-in-hale/).

---

## Syntax Cheat Sheet

### Vocabulary Declarations

| Declaration | Syntax | Description |
|---|---|---|
| **Group** | `group g = { LocusA, fn_b, lib::Item, lib::*, role R, std::log::* } [may_be_empty];` | Names a set of loci, free functions, imported seed members, API role handlers, or Hale-source stdlib modules. |
| **Built-in `program` Group** | `program` *(no declaration needed)* | Implicitly selects every locus and free function declared in the closing entrypoint's own seed (excluding imports). |
| **Domain** | `domain wing = { delta, gamma };` | Declares a finite, closed set of partition or tenant identifiers. |
| **Indexed Effect Family** | `effect knowledge(wing);` | Expands a domain into per-member effect classes (`knowledge(delta)`, `knowledge(gamma)`) and a union wildcard (`knowledge(*)`). |

### Claim Sentences (`claims { <name>: <sentence>; }`)

| Claim Family | Sentence Syntax | What It Proves |
|---|---|---|
| **Reachability Prohibition** | `forbid reaches(SRC, DST)`<br>`  [via { calls, bus }]`<br>`  [during <phase>]`<br>`  [avoiding <gate>];` | No path in the chosen edge relation (`calls`, `bus`, or both) connects group `SRC` (optionally filtered to `<phase>`) to group or `effects(C)` `DST` without passing through `<gate>` (`<group>` or `std::<mod>::*`). |
| **Direct Boundary Allowlist** | `only edges A -> B {`<br>`  publish T; subscribe U;`<br>`};` | Every direct edge from group `A` into group `B` is a bus edge on one of the explicitly listed topics (`call` edges are never allowed). |
| **Capability Budget** | `bound C <= N on paths from G;` | Every execution path starting from group `G` invokes carriers of user effect class `C` (or `secret_use`) at most `N` times across calls and bus hops. |
| **Bus Wiring Existence** | `require subscribes(some G, topic T);`<br>`require publishes(some G, topic T);` | At least one locus in group `G` declares a subscription (or publication) for topic `T` in its `bus { }` block. |
| **State Encapsulation** | `require sealed(all G);` | Every locus in group `G` is annotated with `@sealed`. |
| **Construction Fields** | `forbid builds(G, T { f, … });` | No literal of type `T` in a body of group `G` — transitively through calls, and into the loci those bodies build — sets any of the named fields; a later assignment through a receiver the walk can type as `T` counts. A callee or receiver the walk cannot resolve, or a standard-library locus literal setting a named field, leaves the claim `uncertified` at the site. |
| **Information Flow** | `forbid flows(T.f, args(G));`<br>`forbid flows(T, args(G));` | No value data-dependent on `T`'s field `f` (or on a value of `T`) — through assignment, field reads, string building and formatting, a call's return of a dependent argument — is passed as an argument to a member of `G`. A value kept in locus state, published on the bus, or handed to a call the walk cannot follow leaves the claim `uncertified`. Control dependence and timing are out of scope. |
| **Listener Address** | `require listens(all G, loopback);` | Every listener a member of `G` builds (`std::http::Server`, the tcp and udp listeners, an `api::serve` transport) binds a compile-time constant address on loopback (`127.0.0.0/8`, `::1`, `localhost`, a Unix socket path). An address that is not a literal or a `const` leaves the claim `uncertified` at the listener. |
| **Effect Attribution** | `require attributed(all C);` | Every function that directly performs built-in effect class `C` also declares a user-defined purpose class via `@effects(is: {...})`. |
| **Execution Domain Separation** | `require separate_domains(all G1, all G2);` | Every arranged locus instance in `G1` runs on a distinct execution domain (pool or pinned thread) from every arranged instance in `G2`. |
| **Lossless Bus Routing** | `require no_silent_loss(topic T);`<br>`require no_silent_loss(all G);` | No boundary on topic `T` (or on any route touched by group `G`) is configured to silently drop messages (`swallow`, `drop_old`, `drop_new`, `or discard`, transport `drop`). |
| **Seed Topic Coverage** | `cover topic in seed(alias): subscribed_by(some G);` | Every topic declared in the seed imported as `alias` has at least one subscriber in group `G`. |
| **Keyed Routing Partition** | `cover keys(topic T [in LO..=HI]): delivered_to(exactly_one G);` | Every permitted key on keyed topic `T` is delivered to **exactly one** arranged subscriber instance in group `G`. |
| **Endpoint Cardinality** | `count publishers(topic T) (== \| <= \| >=) N;`<br>`count subscribers(topic T) (== \| <= \| >=) N;` | The number of distinct declared loci publishing or subscribing to topic `T` satisfies the comparison against `N`. |
| **Temporal (safety)** | `require always(P) [invariant Q];`<br>`require before(e1, e2) [invariant Q];`<br>`forbid concurrent(e1, e2) [invariant Q];` | Over the program's transition system: `P` (a predicate over counts like `published(topic T)`, `delivered(topic T at G)`, `born(G)`) holds in every reachable state; event `e2` never happens before `e1` has; no state has a step of each event enabled. Proved through the inductive invariant `Q` (or `P` itself): a wrong or missing one is refused at the claim's line, naming the step that leaves it. |
| **Temporal (progress, conservation)** | `require eventually(P) under fair(G) decreases V;`<br>`require conserves(C) across G;` | From the program's start, every run fair to `G`'s steps reaches a state where `P` holds, proved through the ranking `V` (no step raises it; a step of `G` lowers it wherever `P` fails). Every step of `G` leaves the count `C` unchanged. |
| **Constitution Adoption** | `adopt ConstitutionName;` | Includes all claim sentences from `ConstitutionName` (and its `extends` ancestors) into this `claims` block. |

---

## Proof requirements

These experimental sentences use the same named groups and claim blocks
as reachability and effect claims. Try `tests/lean/verification/values.hl`
for a complete program that combines six of the checks.

```text
claims {
    doubled: require ensures(all prices, result == x * 2);
    same: require equivalent(prices, oracle);
    hidden: require noninterference(all views, secret);
    total: require terminates(all calculations);
    no_wait: require deadlock_free(all calculations);
    nonnegative: require invariant(all accounts, balance >= 0);
}
```

See `tests/lean/verification/contracts.hl` for branches, local bindings
and calls between pure functions. The checker uses signed comparisons
and wrapping 64-bit arithmetic. These contracts describe a cancellation
and a maximum.

```text
cancel_law: require ensures(all reversible, result == old(y));
universal: require ensures(all reversible, forall(k, implies(y == k, result == k)));
bounds: require ensures(all maximum, result >= x && result >= y);
exact: require ensures(all maximum, result == choose(x >= y, x, y));
```

An input is implicitly universally quantified. `old(y)` refers to its
entry value. `forall` introduces an extra `Int`. The checker can split
cases on a test and use facts from that path to prove the result.
For a counterexample, try `result + 1 > old(y)` on the cancellation.
Incrementing the largest signed integer wraps to the smallest.

`equivalent` pairs arguments by position in two singleton groups.
`noninterference` varies just the named parameter and compares return
values. For example, `x + secret - secret` passes. Returning `x + secret`
instead produces two inputs that give different results.

`tests/lean/verification/progress.hl` shows automatic termination
checking for a tail call and a countdown loop. The guard must ensure
that subtracting the positive decrement cannot wrap. The separate
`deadlock_free` check follows calls, including recursive edges, and
requires a closed set of nonblocking bodies.

The invariant checker establishes nonpositive lower bounds on
primitive unsigned fields by range. For a closed locus with signed fields,
it checks the defaults, constructor overrides and every assignment.
`require preserves(all counters, balance == 0 || balance == 5 || balance == old(balance))`
compares each update to the immediately preceding state. See
`tests/lean/verification/state.hl`.

For a record held in a locus field, name both parts of the path.
`require invariant(all windows, active.high >= active.last)` relates
two fields of the active record. `require preserves(all windows,
backup.last == old(backup.last))` checks that the corresponding field
of the backup stays unchanged. See `tests/lean/verification/record.hl`.
This fragment supports one level of records with explicit `Int`
fields. A possible write through a record parameter can leave the
proof open because that argument may refer to the caller's storage.

To reuse a specification, write it as a pure Hale function.

```text
fn doubled_law(x: Int, y: Int) -> Bool { return y - x == x; }
// In a claims block
named: require theorem(all quotes, doubled_law);
```

The compiler supplies the inputs followed by the return value and
proves the Boolean expression universally. Hale generates all proof
terms, including the theorem for a linked function.

If the specification computes the expected result, use `refines`.
The reference takes the same arguments as each implementation.

```hale
fn triple(x: Int) -> Int { return x * 3; }
fn scale(v: Int) -> Int { return v + v + v; }
group scales = { scale };
main locus Calibration {
    claims { agreed: require refines(all scales, triple); }
}
fn main() { Calibration { }; }
```

This checks all signed inputs, including overflow. Add a second
implementation to `scales` and it must agree too. A function returning
`v + v` would already disagree at `1`. This form currently compares
results of pure `Int` functions. The supported branch, call and loop
forms are illustrated in `tests/lean/verification/refinement.hl`.

`tests/lean/verification/linear.hl` compares a serialized account update
to a sequential function of the prior balance and the deposit. The
compiler uses the single field assignment as the linearization point
and proves agreement for all completed histories in commit order.

A straight-line integer function supports `constant_time(all quotes, x)`
under a control and address trace model. To set a budget without timing
assumptions, write `require step_bound(all quotes, 64)`. The compiler
checks the expression's node count. Linked verification also counts
decoded instructions, including the return and any Wasm wrapper.
Ordinary functions keep their hidden caller arena. Use `@export` only
when the function should also be a public callback.

Add an explicit cost model to
check a conditional deadline, for example
`deadline(all quotes, 500 ns, cost(2, 10))`. The bounds are 2 ns per
step and 10 ns of total scheduling delay. Use `--lean-artifact` and
`--check-lean` to check these obligations on linked instructions.

`tests/lean/verification/session.hl` has a keyed worker with a private
`sent` flag. The claim
`require exactly_once(topic Requests, topic Replies, id, session)`
covers all sequences of deliveries, retries, refusals and lost
acknowledgements while that worker retains its state. A successful
first delivery publishes one reply. Repeated deliveries publish none.
The session ends when the worker is replaced. Removing `, session`
requests the stronger recovery guarantee. For this worker Hale shows
a counterexample. A reply goes out, its acknowledgement is lost, the
worker restarts with a clear flag, and the retry produces a second reply.
The session proof also shows which storage properties would prevent
that failure in the model.

The following examples **fail verification with missing evidence**. The
compiler records the typed obligation and explains what is missing.
See `tests/lean/verification/obligations.hl` for a negative example.

| Claim | Required evidence |
|---|---|
| `require exactly_once(topic Requests, topic Replies, id)` | Matching topic keys, plus identity, retry, acknowledgement and recovery histories |
| `require linearizable(all stores, QueueSpec)` | A sequential specification and a legal ordering of each history |
| `require constant_time(all views, secret)` | Paired target traces under a leakage model |
| `require deadline(all views, 250 ns)` | A target cost model and scheduling bounds |
| `require theorem(all views, PriceLaw)` | A pure Hale predicate taking the inputs followed by the result |

[Check the Lean package](./claims-as-theorems.md#value-and-control-proofs)
to see which statements receive theorems and how to check a linked export.

## Formal Grammar

From [`spec/grammar.ebnf`](https://github.com/hale-lang/hale/blob/main/spec/grammar.ebnf):

```text
group_decl        = "group" , IDENTIFIER , "=" , "{" ,
                    [ group_member , { "," , group_member } , [ "," ] ] ,
                    "}" , [ "may_be_empty" ] , ";" ;
group_member      = IDENTIFIER , { "::" , IDENTIFIER } , [ "::" , "*" ]
                  | "role" , IDENTIFIER ;

domain_decl       = "domain" , IDENTIFIER , "=" , "{" ,
                    IDENTIFIER , { "," , IDENTIFIER } , [ "," ] ,
                    "}" , ";" ;
effect_family_decl
                  = "effect" , IDENTIFIER , "(" , IDENTIFIER , ")" , ";" ;

claims_block      = "claims" , "{" , { claim_entry } , "}" ;
                  (* inside main locus: the world tier;
                     at top level: the library tier *)
claim_entry       = ( IDENTIFIER , ":" , claim_form , ";" )
                  | ( "adopt" , IDENTIFIER , ";" ) ;
claim_form        = forbid_form | only_edges_form | bound_form
                  | require_form | cover_form | route_form
                  | count_form | proof_requirement ;
group_operand     = IDENTIFIER , [ "except" , group_members ] ;
proof_requirement = "require" , (
    ("ensures" | "invariant" | "preserves") , "(" , "all" , group_operand , "," , expression , ")"
  | "exactly_once" , "(" , "topic" , topic_ref , "," , "topic" , topic_ref , "," , IDENTIFIER , [ "," , "session" ] , ")"
  | "equivalent" , "(" , group_operand , "," , group_operand , ")"
  | ("noninterference" | "constant_time" | "linearizable" | "theorem" | "refines") ,
      "(" , "all" , group_operand , "," , IDENTIFIER , ")"
  | ("terminates" | "deadlock_free") , "(" , "all" , group_operand , ")"
  | "deadline" , "(" , "all" , group_operand , "," , INT_LIT , "ns" , ")" ) ;

forbid_form       = forbid_reaches | forbid_builds | forbid_flows ;
forbid_reaches    = "forbid" , "reaches" , "(" , claim_set , "," ,
                    claim_set , ")" ,
                    { via_clause | during_clause | avoiding_clause } ;
via_clause        = "via" , "{" , via_relation ,
                    { "," , via_relation } , [ "," ] , "}" ;
via_relation      = "calls" | "bus" ;
during_clause     = "during" , IDENTIFIER ;
avoiding_clause   = "avoiding" , IDENTIFIER ;

only_edges_form   = "only" , "edges" , IDENTIFIER , "->" ,
                    IDENTIFIER , "{" , { edge_grant } , "}" ;
edge_grant        = ( "publish" | "subscribe" ) , topic_ref , ";" ;

bound_form        = "bound" , effect_class_ref , "<=" , INT_LIT ,
                    "on" , "paths" , "from" , IDENTIFIER ;

forbid_builds     = "forbid" , "builds" , "(" , IDENTIFIER , "," ,
                    type_path , "{" , IDENTIFIER , { "," , IDENTIFIER } , "}" , ")" ;
type_path         = IDENTIFIER , { "::" , IDENTIFIER } ;
forbid_flows      = "forbid" , "flows" , "(" , type_path , [ "." , IDENTIFIER ] , "," ,
                    "args" , "(" , ( IDENTIFIER | "std" , "::" , IDENTIFIER ,
                    { "::" , IDENTIFIER } , "::" , "*" ) , ")" , ")" ;
require_form      = require_endpoint | require_sealed
                  | require_listens
                  | require_attributed | require_no_silent_loss
                  | require_separate_domains ;
require_listens   = "require" , "listens" ,
                    "(" , "all" , IDENTIFIER , "," , "loopback" , ")" ;
require_separate_domains
                  = "require" , "separate_domains" , "(" ,
                    "all" , IDENTIFIER , "," , "all" , IDENTIFIER , ")" ;
require_endpoint  = "require" , ( "subscribes" | "publishes" ) ,
                    "(" , "some" , IDENTIFIER , "," , "topic" ,
                    topic_ref , ")" ;
require_sealed    = "require" , "sealed" ,
                    "(" , "all" , IDENTIFIER , ")" ;
require_attributed = "require" , "attributed" ,
                    "(" , "all" , IDENTIFIER , ")" ;
require_no_silent_loss
                  = "require" , "no_silent_loss" , "(" ,
                    ( ( "topic" , topic_ref ) | ( "all" , IDENTIFIER ) ) ,
                    ")" ;

cover_form        = "cover" , "topic" , "in" , "seed" , "(" ,
                    IDENTIFIER , ")" , ":" , "subscribed_by" ,
                    "(" , "some" , IDENTIFIER , ")" ;

route_form        = "cover" , "keys" , "(" , "topic" , topic_ref ,
                    [ "in" , key_bound , "..=" , key_bound ] , ")" ,
                    ":" , "delivered_to" , "(" , "exactly_one" ,
                    IDENTIFIER , ")" ;
key_bound         = [ "-" ] , INT_LIT ;
count_form        = "count" , ( "publishers" | "subscribers" ) ,
                    "(" , "topic" , topic_ref , ")" ,
                    ( "==" | "<=" | ">=" ) , INT_LIT ;

claim_set         = IDENTIFIER
                  | "effects" , "(" , effect_class_ref , ")" ;
topic_ref         = IDENTIFIER , { "::" , IDENTIFIER } ;
effect_class_ref  = IDENTIFIER , [ "(" , ( IDENTIFIER | "*" ) , ")" ] ;
```

All claim introducers (`group`, `domain`, `claims`, `forbid`, `reaches`, `builds`, `flows`, `args`, `via`, `during`, `avoiding`, `only`, `edges`, `bound`, `require`, `cover`, `count`, `seed`, `may_be_empty`, `loopback`, and predicate names) are **contextual keywords**: they are recognized only in grammar position and remain valid as ordinary identifiers elsewhere. Only existing language keywords (`bus`, `publish`, `subscribe`, `on`, `in`) are reserved everywhere.

---

## `group` — the vocabulary

```hale,fragment
group delta_wing = { delta::*, DeltaStore, helper_fn };
group gamma_wing = { gamma::Research };
group probes     = { } may_be_empty;
```

A `group` names a set of declared program elements (loci, free functions, and imported declarations).

### Group Member Forms

| Member Form | Resolution Semantics |
|---|---|
| `Name` | A locus or free function declared in the current seed. If a locus and a free function share `Name`, both are included. |
| `alias::Name` | A declaration imported under `import "..." as alias;`, canonicalized through the compiler's symbol table. |
| `alias::*` | Every locus and free function declared in the seed imported as `alias` (types, topics, and constants are ignored). Single-level and trailing-only (`a::*::b` and `a::b::*` are rejected). |
| `role R` | Every API surface handler method callable by a principal holding role `R` (see [Role groups](#role-groups)). |
| `std::m::*` | Every locus and free function in the Hale-source stdlib module `std::m` (e.g., `std::log::*`), including those of a stdlib file appended only to a program that uses it (`std::io::tcp::Listener`, `std::http::BodyReader`). Native-lowered stdlib modules (`std::math`) are rejected. Allowed only as a `forbid reaches` target or `avoiding` gate. |
| `program` *(built-in)* | Implicitly available in every claim without declaration: includes every locus and free function in the closing entrypoint's own seed (excluding imports). Redeclaring `group program` is an error. |

In `group checks = { scale };`, declare `scale` in the same seed
as `checks`, or import its seed and write `alias::scale`. A caller's
function named `scale` cannot fill a missing member. This also
applies to a policy seed's own groups. To let the adopter choose the
members, leave the group undeclared in the policy and refer to it
from the constitution.

### Set Differences (`except`)

```hale,fragment
group cli_commands = { print_token };
group server_path  = program except { cli_commands, main };
group listeners    = { Ledger, Audit };
group auditors     = listeners except { Ledger };
```

A group may be declared as a **difference**: a base less some exclusions. The base is the built-in `program` or a declared group that is itself no difference; each exclusion is a declaration (any member form above but `role`) or a declared group, whose members are all subtracted. The result is a group like any other: it stands anywhere a group operand goes, and it is judged for vacuity the same way.

The rules keep a difference from silently widening the law that reads it:

- Every exclusion must name members of the base. An exclusion the base lacks is an error, never a no-op (`exclusion `x`: it is not a member of `program``), because an exclusion that removes nothing is a misspelling or a stale law. Membership is judged against the base as declared, so two exclusions may overlap: `four except { left, right }`, with `left = { a, b }` and `right = { b, c }`, is `{ d }`.
- Excluding a locus excludes its methods with it, including the handlers a `role` member of the base holds, whether the locus is named directly or through a group that holds it. Subtracting a role's handlers through a group (`{ Todos, role reader } except { readers }`) keeps the `Todos` locus as a member but leaves the handlers out of the group's functions, so the kept locus does not put them back, in a walk's roots and targets and in an `only edges` destination alike; role handlers that no exclusion names stay in the group (`{ role reader, Sink } except { Sink }` is the reader's handlers).
- A difference's name is declared once, like any group's. A second declaration of it, a difference or not, is the duplicate-name error, and no law over the name is judged.
- An exclusion group that is itself refused (a member that does not resolve, a duplicate, an empty group) refuses the difference: the error is the group's, and no law over the difference is judged.
- A difference travels with its seed. Imported, its base and exclusions still name that seed's groups and declarations, never an importer's group of the same name; a name the seed itself cannot answer stays unknown, whatever the importer declares; and an imported application's `program except { … }` starts from that application's own declarations. An exclusion may name an imported declaration by its alias (`wide except { lib::noisy }`), as a member may.
- A difference that leaves nothing is the vacuity error, unless the group says `may_be_empty`.
- A difference cannot start from another difference (fold the exclusions into one declaration), and `{ … } except { … }` is not a form: declare the member list as a group and name it.
- A stdlib module (`std::m::*`) has no declarations to subtract from or to subtract, so it is refused on either side; a `role` names handler methods, not declarations, so it is refused as an exclusion.

This is the form GH #2223 asked for. `forbid reaches(program, effects(stdio)) avoiding cli_commands` is refused because the gate overlaps the source (a masked source drops roots), where `forbid reaches(server_path, effects(stdio))` says exactly what was meant and bites when any kept member prints.

A difference may also be written inline, wherever a claim form takes a group:

```hale,fragment
quiet:      forbid reaches(program except { cli_commands, main }, effects(stdio));
books_kept: require subscribes(some listeners except { Audit }, topic Orders);
```

The parser declares the inline set as a group of the program (one per distinct spelling, under a name no source can write) and the operand names it, so it behaves exactly as the declared form — the same rules, the same rows in the model, the same `groupDefs` theorem — and its diagnostics spell the set as written. It travels with its seed like a declared difference: imported, it is a group of the application that wrote it, so an importer spelling the same set gets a group of its own over its own `program`, and the imported one is displayed under its alias (`app::program except { quiet }`).

In the generated Lean package (see [Claims as Theorems](./claims-as-theorems.md)), a difference is a `groupDefs` row and the package proves `groups_defined` — the stated members are the base's less the exclusions — before any claim over the group is read.

### Function-Grained Projection and Compile-Time Guards

Claims evaluate at function granularity. Including a locus in a group projects to **all** of its member `fn`s and lifecycle hooks (`birth`, `accept`, `release`, `run`, `drain`, `dissolve`). A free function projects to itself.

A `std::m::*` member is entered by a path call too: `fetch` calling `std::http::get(…)` reaches `std::http::*`, whether the stdlib lowers `get` natively or in Hale, and the witness reads `` `fetch` -> `std::http::get` ``. The call's own effects are its vertex's, so `forbid reaches(fetch, effects(syscall))` is violated at `` `fetch` -> `std::http::get` ``, and `avoiding std::http::*` masks them as it masks a call on the module's loci.

To prevent claims from passing vacuously due to typos or empty sets, `hale check` rejects:

- Unknown single-segment names or undeclared roles (with a did-you-mean hint).
- Unresolved `alias::Name` members or `alias::*` globs over unimported aliases.
- A `role R` member that no `api` surface row requires, unless the group is marked `may_be_empty`.
- Duplicate group declarations.
- Any group that resolves to **zero declarations**, unless explicitly suffixed with `may_be_empty`.
- **Projection vacuity**: A non-empty group whose members contain zero executable methods/hooks (e.g., pure-data loci) when used as a `forbid` or `only edges` endpoint or a `bound` source.

### Role groups

While `requires: [reader]` on an `api` surface row enforces authorization at the transport boundary, a `role <name>` group member lets you prove what code paths an authorized caller can trigger inside the program:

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

`role R` selects the specific handler method (not the entire locus) of every surface row across the program that a caller holding `R` is permitted to invoke:

- Because `editor includes reader`, `role editor` selects both `Todos::add` and `Todos::list`, whereas `role reader` selects only `Todos::list`.
- Any surface row that requires no role (`requires: []`) is callable by all principals and is included in every `role` group.

---

## `domain` and effect families — the data-plane vocabulary

```hale,fragment
domain wing = { delta, gamma };

effect llm;
effect knowledge(wing);

@effects(is: {knowledge(delta)})
fn read(key: String) -> Idea { ... }
```

- `domain <name> = { <id1>, <id2>, ... };` declares a non-empty, closed set of identifiers. It must appear earlier in the same file than any `effect` family referencing it.
- `effect <family>(<domain>);` interns an atomic effect class for each domain member (`knowledge(delta)`, `knowledge(gamma)`) and a composed wildcard class `knowledge(*)` equal to the union of all members.
- Indexed classes work everywhere ordinary effect classes work: `@effects(is:/only:/none:/causes:)`, composed effects (`effect sensitive = { knowledge(delta) };`), claim targets (`effects(knowledge(delta))`, `effects(knowledge(*))`), `bound`, and `@budget(knowledge(delta) = N)`.
- Adding a new identifier to a `domain` automatically places that new instantiation outside existing `@effects(only: {...})` allowlists.

---

## `claims { }` Placement and Scoping Tiers

A `claims { }` block can appear in two places:

1. **World Tier (inside `main locus`)**: Evaluates over the complete, closed application graph. A `main locus` may contain multiple `claims { }` blocks; their entries are concatenated. Inline claims resolve group names within the seed that declares the claim (so importing an application seed into a test preserves the application's own group bindings).
2. **Library Tier (at top level in a library seed with no `main locus`)**: Allows a library seed to state invariants over its own declarations and boundary (see [Library-Tier Claims](#library-tier-claims)). A seed that declares a `main locus` cannot also have a top-level `claims { }` block.

Every claim entry is written `<name>: <form>;`. Claim names must be unique across all blocks in a seed, and every failed claim is a hard compile error.

---

## Claim Sentences Reference

### 1. Reachability Prohibition (`forbid reaches`)

```hale,fragment
iso:        forbid reaches(delta_wing, gamma_wing);
iso_calls:  forbid reaches(delta_wing, gamma_wing) via { calls };
data_iso:   forbid reaches(delta_wing, effects(knowledge(gamma)));
quiet_boot: forbid reaches(positions, effects(llm)) during birth;
gated:      forbid reaches(public_api, ledger) avoiding authorization_gate;
logs_only:  forbid reaches(program, effects(stdio)) avoiding std::log::*;
```

- **Endpoints (`SRC`, `DST`)**: `SRC` must be a group. `DST` may be a group or `effects(<class>)` (where `<class>` is a built-in class, user class, composed class, domain family instantiation, `family(*)`, or `client(Surface)` / `client(*)`). Using `effects(...)` in `SRC` is an error. If a declaration belongs to both `SRC` and `DST`, it immediately violates the claim as a zero-length path.
- **`via { calls, bus }`**: Selects which edges the reachability walk traverses (omitting `via` traverses both):
  - `calls`: Direct calls, `self` methods, handle calls on typed receivers, interface slot defaults, calls into imported seeds, and calls through Hale-source stdlib bodies.
  - `bus`: Connects each statically-known publish site in a visited function to every subscribing handler for that topic or matching `**` wildcard subject (including stdlib loggers like `std::log::Logger` reaching `StdoutSink` -> `println` when `StdoutSink` is instantiated in the program). Note that `via { bus }` alone only follows publish statements directly inside `SRC` functions; omit `via` (or write `via { calls, bus }`) to follow calls that lead to a publish.
- **`during <phase>`**: Filters `SRC`'s projection to a specific lifecycle hook (`birth`, `accept`, `release`, `run`, `drain`, `dissolve`) or method/handler name. Free functions drop out; if the filter leaves zero functions in `SRC`, compilation fails with an error.
- **`avoiding <gate>`**: Removes all vertices in `<gate>` (a declared group or `std::<mod>::*` such as `std::log::*`) from the graph walk. This expresses **mandatory interposition**: proving that `A` cannot reach `B` when `G` is removed proves that every path from `A` to `B` passes through `G`. `<gate>` must be disjoint from both `SRC` and `DST`.

### 2. Direct Boundary Allowlists (`only edges A -> B`)

```hale,fragment
grant: only edges gamma_wing -> delta_wing {
    publish t::ResearchDigest;
};
```

Requires every **direct** edge from group `A` into group `B` to match one of the listed topic grants, reporting all un-granted edges if violated:

- `publish T;` and `subscribe T;` grant the exact same `A -> B` bus edge on declared topic `T`.
- **Direct call edges from `A` to `B` are never grantable** and always violate `only edges A -> B`.
- Bus edges on raw string literals or wildcard subjects without a declared topic cannot be granted and fail closed if they land in `B`.
- `only edges A -> B` checks only direct `A -> B` edges; it does not restrict `B -> A` edges or multi-hop paths through a third group `C`.

### 3. Capability Budgets (`bound C <= N on paths from G`)

```hale,fragment
one_call: bound llm <= 1 on paths from positions;
```

Bounds the per-invocation call-tree sum of a user-declared effect class `C` (or `secret_use`) along any path starting from group `G`, following both call edges and bus hops:

- If a function in `G` calls two helpers sequentially and each invokes an `llm` carrier once, the path cost is `2`.
- Any carrier reachable inside a loop, recursion, unresolved indirect call, untyped receiver, or computed publish subject has an **unbounded** cost and violates any finite bound `N`. A loop or recursion that reaches no carrier costs nothing: repeating zero is zero, so a recursive helper (or the api runtime's request routing) that never touches the class doesn't break the bound.
- For built-in dimensions on a single function (`alloc_per_call`, `stack_bytes`, `block_points`, `publish`, `fanout`), use [`@budget`](./effects.md#quantitative-budgets-budget).

### 4. Wiring, Encapsulation, and Attribution (`require`)

```hale,fragment
wired:      require subscribes(some delta_wing, topic t::Tasks);
feeds:      require publishes(some delta_wing, topic t::Done);
confined:   require sealed(all vaults);
local_api:  require listens(all node_api, loopback);
only_api:   require listens(all program except { node_api, main }, loopback);
no_cred:    forbid builds(hosted_fetch, std::http::BodyReader { bearer });
one_vault:  forbid builds(program except { vault_reader }, std::secret::Credential { vault });
no_prompt:  forbid flows(Request.prompt, args(stream_publish));
no_secret:  forbid flows(Credential, args(std::log::*));
attributed: require attributed(all syscall);
```

- **`require subscribes(some G, topic T)` / `require publishes(some G, topic T)`**: Verifies that at least one locus in `G` declares `subscribe T` or `publish T` in its `bus { }` block.
- **`require sealed(all G)`**: Verifies that every locus in `G` carries `@sealed` (so its `params` fields cannot be read or mutated outside its own methods).
- **`require listens(all G, loopback)`**: Verifies that every listener a member of `G` builds — a `std::http::Server`, a `std::io::tcp::Listener` or `Acceptor`, a `std::io::udp::Reader` or `std::io::udp::bind`, the transport of an `api::serve` site — binds an address that is a compile-time constant on the loopback interface: `127.0.0.0/8`, `::1`, `localhost`, or a Unix socket path. The address is the `host` (`addr`) field as written, the host half of a `bind: "host:port"`, or the Unix `path`; a field left out is the standard library's default (`127.0.0.1` for the http and tcp listeners, `0.0.0.0` for the udp reader). A string literal or a `const` of one is constant; a parameter (`self.host`), an argument or a call's result is not, and the claim is `uncertified` at the listener, saying why — a configurable bind address has to be stated in the law. A member that builds no listener satisfies it, so `require listens(all program except { api, main }, loopback)` reads "only the api is exposed". The listener is a site of the function whose body builds it (a method, a hook, a free fn) or of the locus for a `params` default; a listener `api::serve` adds is the main locus's.
- **`require attributed(all C)`**: Verifies that every function directly performing built-in effect class `C` carries a user-declared effect classification `@effects(is: {...})`.
- **`forbid flows(T.f, args(G))`** and **`forbid flows(T, args(G))`**: Verifies that no value data-dependent on the source — a read of `T`'s field `f`, or for a whole type any value that holds a `T` (a record holding one holds it too) — is passed as an argument, or as a method's receiver, to a member of `G`: a function of the group, or a call into a standard-library module it holds (`args(std::log::*)` names the module inline). Within a body, a value depends on what it is computed from: an assignment or a `let`, a field read, an operator (`"x-prompt: " + p`, a formatted string), a literal's fields, a loop's element, a `match` arm's binding, a standard-library call's arguments (`p.trim()`), an `or` handler's `err`. Across a call, the walk enters the callee through its parameters and comes back through the callee's summary — which of its parameters its return depends on — so `stream_publish(header_of(req), …)` with a `header_of` that formats `req.prompt` is a violation, while a helper handed the model is not one, even when the same helper is handed the prompt elsewhere. A whole value of the type handed to the sink, or formatted by a standard-library call, carries the field with it. The witness names the caller, the sink, the argument and the path through the functions (`` `Api::submit` passes a value of `Request.prompt` to `stream_publish` as argument 1 (from a read of `.prompt` in `header_of`: header_of → Api::submit) ``). Fail-closed: a value written to a field of the locus (`self.last = req.prompt`, read back by another method), written through a parameter, published on the bus (`Prompts <- …`), kept in a form, or handed to a call through a function value leaves the claim `uncertified` at the site — the walk does not follow it there. Explicit flows only: a branch on the prompt that picks which constant to publish is control dependence, and out of scope. Name the sink group with a group, even of one function (`group stream_publish = { stream_publish };`).
- **`forbid builds(G, T { f, … })`**: Verifies that no construction site a body of `G` reaches sets a named field of `T`. A construction site is a literal `T { f: … }`, by the fields it writes explicitly (`T`'s own defaults are `T`'s, never the literal's), or a later assignment `x.f = …` through a receiver the walk can type as `T` — `self` and its fields, an annotated local or parameter, a local bound to a literal. The walk is `forbid reaches`'s: the group's functions and loci, every call (direct or dispatched), and every literal of a program locus — into the locus's `params` defaults (less those of the params the literal supplies, which never run) and the hooks building it runs, and on into the loci those defaults build and the functions they call; an argument default runs at a call that leaves the argument out, as the caller's; a field assignment builds nothing; a literal of a record type evaluates the defaults of the fields it leaves out, so a literal a default holds is the builder's. The type is written as a literal's path is: the program's own, an imported seed's through its alias, or a standard-library path. Fail-closed: a call through a function value or on an untyped receiver, an assignment through a receiver the walk cannot type, a literal of a type it cannot resolve, and — for a standard-library `T` — a standard-library locus literal setting a named field (an interior whose defaults may hand the field on to a `T` it builds, as `std::http::SseReader` hands `bearer` to its `BodyReader`) leave the claim `uncertified` at the site, saying why. The witness of a violation names the builder, the type, the field and the path the walk took.

### 5. Execution-Domain Separation (`require separate_domains`)

```hale,fragment
isolate_io: require separate_domains(all workers, all gateways);
```

Verifies that every arranged locus instance in `workers` executes on a different runtime domain from every arranged locus instance in `gateways`:

- **Domain identity**: Each named cooperative pool is one domain; each `pinned` locus instance (or replica) is its own domain; an unplaced child locus inherits its parent's domain (so two unplaced children of the same pinned parent share a domain).
- **Group selection**: Groups select locus declarations directly (not child subtrees; include child declarations in the group if they should be checked). Both groups must select at least one locus with a non-zero instance count (empty groups or zero-instance loci are rejected as `invalid`, even with `may_be_empty`).
- If two instances share a domain, the claim is `violated` and prints both instance paths and their shared domain. If an instance's placement cannot be statically resolved, the claim reports `uncertified`.

### 6. Lossless Bus Configuration (`require no_silent_loss`)

```hale,fragment
payments_arrive: require no_silent_loss(topic Payments);
money_is_safe:   require no_silent_loss(all money);
```

Verifies that no modeled boundary on topic `Payments` (or on any bus route published or subscribed by a member of `money`, including routes covered by wildcard patterns like `"pay.**"`) is configured to silently discard messages:

| Route Boundary | Configuration Checked | Violates `no_silent_loss` When Set To | Non-Silent Alternatives |
|---|---|---|---|
| **Keyed Topic Routing** | Topic's `on_unmatched:` policy | `swallow` *(default on keyed topics)* | `on_unmatched: fail;` or `on_unmatched: fallback;` (with a `where key == _` subscriber) |
| **Subscriber Queue** | Subscription's `bounded(N, ...)` policy | `drop_old` or `drop_new` | Unbounded subscription queue |
| **Publish Call Site** | Send statement's `or` handler | `or discard` | Plain send (on non-failing topic), `or raise`, or `or wait` |
| **Transport Binding** | External transport loss policy | `drop` | `listen` binding, or `connect` binding where every send uses `or wait` |

Example of a route that violates `no_silent_loss`:

```hale,refused
type Payment { account: Int = 0; cents: Int = 0; }

topic Payments {
    payload: Payment;
    subject: "payments";
    keyed_by account;
}

locus Ledger {
    params { booked: Int = 0; }
    bus { subscribe Payments as on_payment bounded(64, drop_old) where key == 1; }
    fn on_payment(p: Payment) { self.booked = self.booked + p.cents; }
}

locus Gateway {
    bus { publish Payments; }
    fn pay(account: Int, cents: Int) {
        Payments <- Payment { account: account, cents: cents };
    }
}

group money = { Ledger, Gateway };

main locus App {
    params { ledger: Ledger = Ledger { }; gate: Gateway = Gateway { }; }
    claims {
        payments_arrive: require no_silent_loss(topic Payments);
        money_is_safe:   require no_silent_loss(all money);
    }
    run() { self.gate.pay(1, 500); }
}
fn main() { App { }; }
```

```text
claim `payments_arrive` violated: route `Payments` is configured to discard silently — topic `Payments` keyed by `account` is `on_unmatched: swallow`; subscriber `Ledger::on_payment` on `Payments` is `bounded(64), on_full: drop_old`
```

To satisfy the claim, configure the topic with `on_unmatched: fail;`, remove `bounded(64, drop_old)` from the subscriber, and handle the fallible send with `or raise`:

```hale,fragment
topic Payments {
    payload: Payment;
    subject: "payments";
    keyed_by account;
    on_unmatched: fail;
}
// Ledger:  subscribe Payments as on_payment where key == 1;
// Gateway: Payments <- Payment { account: account, cents: cents } or raise;
```

> [!NOTE]
> **When `no_silent_loss` Reports `uncertified`**:
> - A send routes its refusal into a custom inline handler (`or println("dropped")` or `or fail ...`) whose behavior the model cannot verify.
> - A `connect` transport binding is used without `or wait` on every send.
> - An unmodeled adapter hole or a runtime-computed publish subject (`self.subject <- v`) whose declared `publish` pattern covers the route prevents complete static inspection.

### 7. Seed Topic Coverage (`cover topic in seed`)

```hale,fragment
no_orphans: cover topic in seed(t): subscribed_by(some positions);
```

Verifies that every topic declared in the seed imported under alias `t` has at least one subscribing locus in group `positions`. Reports all uncovered topics on failure.

### 8. Keyed Routing Partitions (`cover keys`)

```hale,fragment
one_worker: cover keys(topic Orders in 0..=3): delivered_to(exactly_one workers);
whole_type: cover keys(topic Orders): delivered_to(exactly_one workers);
```

Verifies that for every permitted key on a `keyed_by` topic, **exactly one** arranged subscriber registration in the named group receives that key (neither zero recipients nor overlapping recipients):

```hale,refused
type Order { shard: Int = 0; qty: Int = 0; }
topic Orders { payload: Order; subject: "orders"; keyed_by shard; }

locus Worker {
    params { seen: Int = 0; }
    bus { subscribe Orders as on_order where key == replica; }
    fn on_order(o: Order) { self.seen = self.seen + o.qty; }
}

locus Audit {
    params { n: Int = 0; }
    bus { subscribe Orders as on_any; }
    fn on_any(o: Order) { self.n = self.n + 1; }
}

group workers = { Worker };

main locus App {
    params { w: Worker = Worker { }; audit: Audit = Audit { }; }
    placement { w: pinned(cores = 0..4, replicas = 4); }
    bus { publish Orders; }
    claims {
        one_worker: cover keys(topic Orders in 0..=5): delivered_to(exactly_one workers);
    }
    run() { Orders <- Order { shard: 1, qty: 2 }; }
}
fn main() { App { }; }
```

Because `w` has 4 replicas (`0..=3`) and the claim requires `0..=5`, keys `4..=5` have no recipient in `workers`:

```text
claim `one_worker` violated: not every key of `Orders` reaches exactly
one registration of `workers` — uncovered: no registration of `workers`
receives keys 4..=5 (the publish is silently swallowed; its recipients
lie outside the group: `Audit::on_any`)
```

Note that `Audit` (which subscribes to all keys of `Orders`) does not cause an overlap violation because `Audit` is outside `workers`. Changing the interval to `in 0..=3` satisfies the claim.

- **Key Domain**: `in LO..=HI` specifies an inclusive integer range (negative bounds like `in -3..=3` are valid). When `in LO..=HI` is omitted, the domain is the full key type (`Int`, `Bool`, etc.), which requires a `where key == _` fallback subscriber on an `on_unmatched: fallback` topic to cover unmatched keys.
- **Fail-Closed Conditions for `cover keys`**:

| Condition | Verdict | Reason |
|---|---|---|
| Dynamic key filter (`where key == self.id`) on an instantiated subscriber | `uncertified` | Key filter is not a literal or `replica` constant. |
| Subscribing locus spawned dynamically outside `main` arrangement | `uncertified` | Instance population is not statically bounded. |
| Unmodeled hole hiding subscriptions, counts, or filters on `T` | `uncertified` | Subscriber set is incomplete. |
| No `in LO..=HI` interval and no known publish site (or an unresolved computed-subject publisher on `T`'s wire) | `uncertified` | Permitted key domain cannot be established without `in LO..=HI`. |
| Topic `T` does not declare `keyed_by` | `invalid` | Topic is unkeyed. |
| `in LO..=HI` used on a non-`Int` key field (e.g., `Bool` or `String`) | `invalid` | Integer interval requires an `Int` key field. |
| Target group has no locus members | `invalid` | Free functions cannot hold subscriptions. |

### 9. Endpoint Cardinality (`count publishers` and `count subscribers`)

```hale,fragment
single_writer: count publishers(topic t::Tasks) == 1;
consumed:      count subscribers(topic t::Done) >= 1;
capped:        count subscribers(topic t::Audit) <= 2;
```

Counts the number of **distinct declared loci** that publish or subscribe to the topic. To count replicated runtime instances across a multi-binary deployment, use `count` inside a `fleet locus` ([Multi-Binary Services](./services/multi-binary.md#multi-binary-verification-fleet-locus)).

### 10. Temporal Claims (`require always`, `require before`, `forbid concurrent`)

```hale,fragment
answered: require always(published(topic Replies) <= delivered(topic Requests at server))
    invariant published(topic Replies) + sending(topic Replies) <= delivered(topic Requests at server);
ordered:  require before(birth(client), birth(server));
apart:    forbid concurrent(deliver(topic Requests at server), birth(client))
    invariant pending(topic Requests at server) + delivered(topic Requests at server)
        + sending(topic Requests) <= born(client);
```

These read the program as a transition system ([Claims as Theorems](./claims-as-theorems.md#the-transition-system)): counters for every subject, subscription and locus, and a step for every birth, `run`, delivery, teardown and send. A predicate compares linear expressions over **counts** — `published(topic T)`, `pending(topic T [at G])`, `delivered(topic T [at G])`, `sending(topic T [at G])` (sends a handler has begun and not yet made), `born(G)`, `ran(G)`, `ended(G)` — joined by `and`; an **event** — `birth(G)`, `publish(topic T)`, `deliver(topic T [at G])`, `run(G)`, `teardown(G)` — is the count of its occurrences.

Each claim is proved through an **inductive invariant**: the `invariant` you write, or the claim itself. The compiler checks that it holds at the start (every count zero), that every step keeps it, and that it implies the claim. "No reply without a request" is not inductive on its own: the reply's send moves `published(topic Replies)` while nothing else says a request came. Counting the replies in flight closes it: every delivery adds one to `delivered` and one to `sending`, every send moves one from `sending` to `published`.

When the check fails, the claim is `uncertified` at its line, and the message names what failed: an invariant atom the start breaks, **the step that leaves the invariant** (with its location — a send at the `T <- v` that makes it), or a claim atom the invariant does not imply. When a short run of the system reaches a state the claim rules out, the message shows the run. A claim false at the start is `violated`.

### 11. Progress and Conservation (`require eventually`, `require conserves`)

```hale,fragment
drained: require eventually(pending(topic Work at relay) == 0) under fair(relay)
    decreases tokens(topic Work);
kept:    require conserves(tokens(topic Work) + tokens(topic Done)) across relay;
```

`eventually(P) under fair(G)` says: once the program is up (every locus of the static tower born, nothing torn down), every run in which the steps of `G` are not starved — a handler of `G` that has work eventually runs — reaches a state where `P` holds, and so does a run that stops: one that stops short of `P` breaks the claim. It is proved through the **ranking** after `decreases`, a count that no step raises and that a step of `G` lowers wherever `P` fails. `tokens(topic T [at G])` counts the messages of `T` in flight, queued or being sent, which is what a queue that empties is usually ranked by: here every job the source sends is a token, and only the relay's delivery takes one away.

A wrong ranking is refused at the claim's line naming the step that raises it — `pending(topic Work at relay)` alone rises when the source's send lands — and a missing one asks for it.

`conserves(C) across G` says every step of `G` leaves the count where it was: the relay answers each job with exactly one done, so the jobs and dones in flight together stay constant across it. A relay that answers only some jobs is refused, naming its delivery and what it moves the count by.

---

## Library-Tier Claims

A library seed (a directory with no `main locus`) can declare a top-level `claims { }` block over its own loci, functions, and topics:

```hale,fragment
type Charge { amount: Int; }
topic Charges { payload: Charge; }

locus Wire {
    params { seen: Int = 0; }
    bus { subscribe Charges as on_charge; }
    fn on_charge(c: Charge) { self.seen = self.seen + c.amount; }
}

group settlers = { Wire };

claims {
    single_settle: count subscribers(topic Charges) <= 1;
    wired: require subscribes(some settlers, topic Charges);
}
```

Library-tier claims **travel with the import**:

- When the library seed is checked standalone (`hale check lib/pay`), its claims are evaluated against the library's own declarations.
- When an application imports `lib/pay as pay`, `pay`'s claims are re-evaluated over the **merged application graph**. If the application adds a second subscriber to `pay::Charges`, `hale check` fails the application build citing ``claim `pay::single_settle` violated`` and pointing to the library's claim declaration.

---

## Evaluation Model,Verdicts, and Fail-Closed Rules

Every claim and lowered function certificate (`@effects`, `@budget`, `@phase_effects`) evaluates to one of four verdicts:

| Verdict | Meaning | Required Action |
|---|---|---|
| `holds` | Proved over all modeled paths. | None (passes build). |
| `violated` | Disproved; a concrete counterexample path or configuration exists. | Fix the code or configuration identified by the witness. |
| `uncertified` | Well-formed claim, but the program graph contains an unresolvable edge (indirect call, untyped receiver, computed publish subject). | Refactor the unresolvable call/publish into a statically typed form. |
| `invalid` | The claim or group declaration itself is malformed (e.g., undeclared group member or empty group without `may_be_empty`). | Fix the claim or group syntax. |

Both `violated`, `uncertified`, and `invalid` fail `hale check`.

### How Indirect Calls, Receivers, and Interfaces Are Resolved

1. **Function Pointers & Indirect Calls**: A call through a local `let f = target_fn; f()` resolves directly to `target_fn`. A call through a function-typed parameter or variable fans out conservatively to every function referenced as a value in the program with a matching signature. Only an indirect call with zero matching candidates reports `uncertified`.
2. **Method Receivers**: The analyzer resolves types for local variables, `self` fields, chained struct/locus fields, struct literals (an imported seed's `dep::Conn { }` included), function return values, uniform `if`/`else` expressions, `or`-unwrapped expressions, single-slot `.get(i)` calls, and `for` loop variables over arrays or capacity slots. Where it cannot read the type from the code (a stdlib call's result such as `std::metrics::gauge(…).set(v)`, an `or`-unwrapped stdlib call bound to a local, an `if` whose branches return an interface, an element of an array of loci such as `self.ps[i].close()`), it uses the type the checker gave the receiver, and an interface-typed receiver reaches every implementation. A method call on a receiver neither can type reports `uncertified` with a hint to bind the receiver to a typed local variable.
3. **Interface Dispatch Fan-Out**: Calling a method on an interface type (`handler.handle(ctx)`) fans out to all loci in the closed world that structurally satisfy the interface. Reachability walks visit all alternatives; quantitative bounds (`bound`, `@budget`) take the **maximum** across alternatives at a single call site.
4. **Interface Field Narrowing**: When an interface call is made through a locus field (`self.h.dep.apply(x)`), the compiler narrows the target set to only the concrete loci actually stored into that field across struct literals and default parameters in the closed application (unless the field is assigned dynamically or the seed has no `main locus`).
5. **Uninhabited Interfaces**: If zero loci in the closed world satisfy an interface, call sites on that interface are dead code, contribute no edges, and are recorded in the topology artifact under `unknowns` (`uninhabited_interface_call:<iface>.<callee>`).
6. **Locus Literals**: Building a locus runs code no call names: its `params` defaults, its `birth` and `run`, and later its `drain` and `dissolve`. A `forbid reaches` walk takes each literal as a step to what the build runs, so a function that only writes `let r = Reads { };` reaches `Reads::birth`, and the witness reads `` `f` -> `Reads { }` -> `Reads::birth` ``. An imported seed's locus (`dep::Conn { }`) and a stdlib one (`std::http::BodyReader { … }`) are the same step, and so is the `accept` of the owner the child bubbles to. A fn's inferred effects (`@effects`, the `.hale.effects` manifest) and `bound` follow the same step: `@effects(none: {env})` on that `f` is violated through `Reads::birth`, and `bound` counts what a build carries.
7. **Bound Publishes**: A topic the main locus binds to an adapter (`bindings { Pinged: Out { }; }`) hands every publish to the adapter's `send`, so a walk takes the publish as a bus step to that `send`, as it does to a subscriber's handler. A function that only writes `Pinged <- Ping { n: 1 };` reaches whatever `Out::send` reaches, and the witness reads `` `Pinger::ping` -(publishes "Pinged")-> `Out::send` -> `forbidden` ``. A publish the stdlib makes on the bound wire (a `std::log::Logger` writing a subject the main locus binds) is the same step, and so are an imported seed's adapter (`nats::NatsAdapter { }`) and a hub's stream. `bound` counts what the `send` carries, `only edges` treats the publish as an edge into the adapter's locus, granted by `publish Pinged;`, and a `depends:` set counts the bound topic among the upstreams of whatever the adapter publishes into.

---

## Diagnostics Catalog

### Parse Errors

| Condition | Diagnostic Summary |
|---|---|
| `claims { }` inside a non-`main` locus | `"only valid inside main locus"` |
| Unknown claim verb | Lists the valid claim verbs (`forbid`, `only`, `bound`, `require`, `cover`, `count`, `adopt`). |
| `via { }` empty or unknown relation | `"must name at least one relation"` / `"the composable relations are calls and bus"` |
| Nested glob in group (`a::*::b` or `a::b::*`) | `"the glob is trailing-only"` |
| Empty key interval in `cover keys` (`3..=0`) | `"the key interval 3..=0 is empty"` |
| Negative bound or count | `"expected an integer bound after <="` / `"expected an integer after the comparison"` |
| Empty or duplicate `domain` | `"has no members"` / `"declared more than once"` |
| Effect family over a `domain` not declared earlier in the file | `"declare domain X = { … }; above the family"` |
| Effect-mask overflow (> 54 user atomic classes) | Rejected at the `effect` declaration (`fail-closed`). |
| Duplicate `@budget` key or built-in effect class used as user budget key | `"state it once"` / points to built-in `@budget` dimension names. |

### Vocabulary & Reference Errors (`invalid` / `uncertified`)

| Condition | Verdict & Diagnostic Summary |
|---|---|
| Unknown group member or undeclared `role R` | `invalid`: `"names no declared locus or fn"` / `"names no declared role"` + did-you-mean |
| `role R` not required by any surface row (without `may_be_empty`) | `invalid`: `"no surface row requires role R"` |
| Unresolved `alias::Name` or `alias::*` | `invalid`: `"does not resolve — no imported declaration matches"` / `"names no import alias"` |
| Duplicate group or duplicate claim name | `invalid`: `"declared more than once"` |
| Empty group without `may_be_empty` | `invalid`: `"holds vacuously — say may_be_empty"` |
| Projection vacuity (group has no executable methods/hooks) | `invalid`: `"projects to no executable … vertices"` |
| Unknown group or undeclared effect class in a claim | `invalid`: `"never declared"` + did-you-mean |
| `effects(...)` used in `SRC` position of `forbid reaches` | `invalid`: `"sources must be declared groups"` |
| Built-in effect class used in `bound` (other than `secret_use`) | `invalid`: points to `@budget` dimension spellings |
| Unknown topic in grant, `require`, or `count` | `invalid`: did-you-mean over declared topics |
| `cover topic in seed(alias)` where `alias` declares no topics | `invalid`: `"the coverage domain would be empty"` |
| `no_silent_loss(all G)` where `G` neither publishes nor subscribes | `invalid`: `"names no route"` |
| `separate_domains` over a group with no loci or zero-population locus | `invalid`: cannot certify separation without arranged instances |
| `during <phase>` matching zero functions in `SRC` | `invalid`: `"a claim over an empty phase holds vacuously"` |
| `avoiding <gate>` overlapping `SRC` or `DST` | `invalid`: `"masking an endpoint makes the claim weaker than it reads"` |
| Unresolvable call, receiver, filter, or dynamic population | `uncertified`: `"cannot be certified: …"` + remediation hint |

### Claim Violations (`violated`)

| Claim Verb | Witness Reported in Diagnostic |
|---|---|
| `forbid reaches` | Minimal counterexample path (`->` for calls, `-(publishes "subject")->` for bus hops) with source spans. |
| `only edges` | Every un-granted `A -> B` edge alongside the declared grant list. |
| `bound` | Measured call-tree count + heaviest chain, or the specific unbounded condition (loop, recursion, etc.). |
| `require subscribes / publishes / sealed / attributed` | The group or class and the missing declaration or annotation. |
| `require listens` | Every listener bound outside the class, by its builder, transport and address (`` `Wide::birth` builds `std::io::tcp::Listener` bound to `0.0.0.0` ``), each site a related location. An address that is not a literal or a `const` is `uncertified` instead, naming the site and the read ("it reads `self.host`"). |
| `forbid builds` | Every construction setting a forbidden field, by its builder, the type, the fields and the path the walk took (`` `Http::make` builds `Reader` setting `bearer` (reached from `hosted_fetch`: Fetcher::get → Http::make) ``), each site a related location. A site the walk cannot see through — an unresolvable call, an untypable receiver, an unresolved type, a standard-library interior setting the field — is `uncertified` instead, naming the site and why. |
| `forbid flows` | Every argument a source's value reaches, by the caller, the sink, the argument's position and the path through the functions, the argument and the source as related locations. A store, a bus hop or an unresolvable call the value reaches, or an untyped value that may hold the source, is `uncertified` instead, naming the site and why. |
| `require separate_domains` | Both colliding instance paths, their shared execution domain, and source locations. |
| `require no_silent_loss` | Every silent boundary setting (topic `on_unmatched`, subscriber queue policy, send `or discard`, binding `drop`). |
| `cover topic in seed` | Every uncovered topic in the imported seed. |
| `cover keys` | Every uncovered key/interval, or the overlapping subscriber registrations sharing a key. |
| `count` | Actual count of distinct declared loci and their names. |

---

## One law, many entrypoints

In a multi-binary system, copying a `claims { }` block across entrypoints risks drift. A **constitution** ([Constitutions](./constitutions.md)) declares a named set of claims once at the top level so multiple `main locus` entrypoints can `adopt` it:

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

### Extending Constitutions (`extends`)

A constitution can extend one or more base constitutions using `extends`:

```hale
constitution Dev extends Core {
    no_real_payments: forbid reaches(app, payment_provider);
}
```

Composition is strictly **additive (union-only)**: a derived constitution can add new named claims, but cannot override or weaken an inherited claim name:

```hale
constitution B extends A { rule: count publishers(topic T) == 9; }
//                         ^ compile error if `A` already declares `rule`
```

Diamond inheritance (`D extends B, C` where both `B` and `C` extend `A`) deduplicates `A`'s clauses by declaration origin automatically.

### Binding a constitution to a deployment target

To apply environment-specific constitutions (such as `Dev` vs. `Prod`) without modifying source files, configure `[claims]` and `[environments.<name>]` in `hale.toml`:

```toml
[claims]
base = "Core"                 # Enforced in EVERY environment (or set `no_base = true`)

[environments.dev]
constitution = "Dev"          # Merged with `base` for dev checks
entrypoints  = ["apps/prober", "apps/dashboard"]

[environments.prod]
constitution = "Prod"         # Use `source_only = true` if prod adds no extra constitution
entrypoints  = ["apps/prober"]
```

Check a single environment, run the full `(entrypoint, environment)` matrix, or inject a constitution ad-hoc from the CLI:

```sh
hale check apps/prober --env prod              # Checks apps/prober with Core + Prod
hale check --matrix                            # Checks all (entrypoint, environment) pairs in hale.toml
hale check apps/prober --adopt std::law::Standard  # Injects a constitution for one run
```

- **`std::law::Standard`**: Built-in standard library constitution that enforces structured logging (`logs_structured: forbid reaches(program, effects(stdio)) avoiding std::log::*;`), rejecting raw `println` calls in application code.
- **Required Group Vocabulary in Adopting Entrypoints**: Every group referenced by an adopted constitution (other than the built-in `program` group) must be declared in the adopting entrypoint (or imported from a shared policy seed). If an entrypoint intentionally omits a component, declare an explicit empty group:

```hale
group payment_provider = { } may_be_empty;
```

### Checking Multi-Seed Workspaces (`--workspace`)

Because `hale check <dir>` checks a single seed (compilation unit), use `--workspace` to check every seed and `*_test.hl` file in a repository:

```sh
hale check --workspace .
hale verify --workspace .
```

`--workspace` evaluates every seed and test file even if an earlier one fails, skipping `vendor/`, `target/`, and dot-directories. Because each seed has its own model, single-seed artifact flags (`--dump-topology`, `--check-topology*`) cannot be combined with `--workspace`.

---

## The Topology Artifact (`.hale.topology`)

`hale check` can export the verified program model, inferred effects, and claim verdicts as a deterministic, cryptographically digested JSON artifact (`.hale.topology`):

```sh
# Export topology to stdout or a file (note: file path requires `=`)
hale check app --dump-topology > .hale.topology
hale check app --dump-topology=.hale.topology

# CI Gates:
hale check app --check-topology .hale.topology        # Exact snapshot gate (model + law + spans)
hale check app --check-topology-shape .hale.topology  # Model identity gate (`shape_hash` only)
```

| Gate Flag | What It Compares | When to Use |
|---|---|---|
| `--check-topology <file>` | Whole-file `artifact_digest` (model, claims, topics, and byte-offset provenance spans). | Strict review gate where any source motion, claim rename, or model change requires updating the baseline. |
| `--check-topology-shape <file>` | Model `shape_hash` (loci, functions, call/bus relations, groups, phases, derived effects, unknowns) plus `artifact_digest` integrity verification. | CI gate that ignores line-number shifts, comment edits, and claim renames while catching any structural or effect change. |

### Visualizing Diagrams (`hale topology graph`)

Render deterministic SVG or Mermaid architecture diagrams directly from a committed `.hale.topology` file without touching source files:

```sh
hale topology graph .hale.topology                          # SVG to stdout (default `system` view)
hale topology graph .hale.topology --format mermaid
hale topology graph .hale.topology --view claim --claim apart -o claim.svg
```

Available `--view` modes:

- `system`: Loci, functions (with phase and effect badges), topics, and call/publish/subscribe edges.
- `code`: Functions and call-graph edges only.
- `bus`: Bus topics, publishers, and subscribers only.
- `claim`: Highlights the groups and verdict of the claim specified by `--claim <name>`. A group highlights exactly the functions the claim was judged over; a set difference highlights what it keeps, its base's functions less its exclusions.
- `residue`: Highlights unresolved analysis holes as first-class nodes.

### Semantic Model Diffing (`hale model diff`)

Compare two topology artifacts semantically to review structural, contract, effect, and claim changes between revisions:

```sh
hale model diff before.topology after.topology --text
hale model diff before.topology after.topology          # Outputs versioned JSON diff
```

```text
hale model diff  before.topology  ->  after.topology
classification: model-shape  (shape_hash 560bb0… -> 578951…)
legend: + added  - removed  ~ renamed  > moved  * split/joined  ? ambiguous  ! changed in place
classes: identical · source-only (no model or contract change) · contract (a contract or effect moved, shape_hash unmoved) · model-shape
declarations:
  ~ locus Worker -> Crew  (renamed; shape unchanged)
  + locus Pager  (main.hl bytes 248..253)
  + topic Alerts  (main.hl bytes 71..77)
contracts:
  ! locus App params: +limit: Int
  ! locus App publishes: +Alerts
effects:
  ! fn Crew::on_e gains publish
law:
  + claim quiet: count publishers(topic Out) == 0  [violated]
```

### Topology Artifact Schema (`1.26`)

```json
{
  "schema": "1.26",
  "semantics": 1,
  "shape_hash": "<fnv1a-64 over the model half>",
  "sorts":     { "loci": ["..."], "fns": ["..."], "topics": ["..."] },
  "sealed":    [ "<@sealed loci>" ],
  "relations": {
    "calls": [ {"from": "...", "to": "...", "loop": true, "unbounded": true, "via_interface": "<iface>"} ],
    "calls_via_stdlib": [ {"from": "...", "to": "...", "loop": true} ],
    "publishes": ["..."],
    "subscribes": ["..."]
  },
  "groups":    { "<name>": ["<members as declared>"] },
  "labels":    { "<fn>": ["<declared effect classes>"] },
  "phases":    { "<fn>": {"phase": "...", "kind": "hook|method"} },
  "seeds":     { "<alias>": ["<member decls>"] },
  "effects":   { "<fn>": ["<derived effect classes>"] },
  "supervision": [ {"locus": "...", "child": "...", "err": "...", "ops": ["..."], "retry_bound": 3} ],
  "unknowns":  [ {"fn": "...", "reasons": ["indirect_call | untyped_receiver_call:<callee> | uninhabited_interface_call:<iface>.<callee> | computed_publish"]} ],
  "endpoint_identity": [ {"verb": "...", "fn": "...", "wire": "...", "topic": "..."} ],
  "sources":   [ {"id": 0, "path": "...", "digest": "..."} ],
  "provenance": { "calls": ["..."], "publishes": ["..."], "subscribes": ["..."], "decls": {}, "supervision": ["..."] },
  "topics":    [ {"name": "...", "subject": "...", "shape": "...", "payload_hash": "..."} ],
  "endpoints": [ {"verb": "publish|subscribe", "subject": "...", "via": "site|declaration"} ],
  "declares_publish": [ {"locus": "...", "subject": "..."} ],
  "contracts": [ {"locus": "...", "sealed": false, "params": [], "methods": [], "publishes": [], "subscribes": [], "supervises": [], "instances": []} ],
  "bindings":  [ "<declared bindings: topic, transport, role>" ],
  "observe":   [ {"param": "...", "kind": "...", "backend": "...", "host": "...", "port": 0, "path": "..."} ],
  "listens":   [ {"owner": "<fn or locus>", "transport": "std::http::Server", "host": "127.0.0.1", "loopback": true, "file": "...", "span": [0, 0]} ],
  "builds":    [ {"owner": "<fn or locus>", "type": "Reader", "opaque": false, "how": "literal|assign", "fields": ["bearer"], "default_of": "<param, when in a default>", "file": "...", "span": [0, 0]} ],
  "flows":     { "nodes": [ {"owner": "<fn or locus>", "node": "read 0", "holds": ["Request"], "receiver": "Request", "field": "prompt"} ], "calls": [ {"owner": "...", "call": 0, "fn": "stream_publish"} ], "edges": [ ["<owner>", "read 0", "arg 0.1"] ] },
  "sys":       { "counters": ["published(Replies)", "..."], "transitions": [ {"row": 0, "locus": "Server", "trigger": "deliver", "step": "...", "functions": [], "outputs": [ {"subject": "Replies", "lo": 1, "hi": 1} ], "spawns": [], "writes": []} ], "runs_under": [ {"instance": "App.server", "principal": "program", "declared": false} ], "steps": [ {"row": 0, "send": "Replies", "guard": [ {"terms": [[0, 1]], "const": -1} ], "effect": [ [0, 1, 1] ], "teardown": false} ] },
  "claims":    [ {"name": "...", "form": "...", "result": "holds|violated|uncertified|invalid", "ordinal": 0, "source": "Core"} ],
  "lowered":   [ {"subject": "...", "form": "...", "result": "holds", "ordinal": 0} ],
  "law":       { "law_digest": "...", "inputs_digest": "...", "fn_universe": [], "loci": [], "groups": [ {"name": "...", "display": "...", "fns": ["<members a law is judged over>"]} ], "topics": [], "subjects": [], "effect_classes": [], "legacy": [], "issues": [], "rows": [] },
  "capabilities": { "exact_calls": true },
  "adequacy":  { "reachability": "exact", "boundary": "exact", "endpoint": "exact", "bound": "exact", "certificate": "exact", "causes": "exact", "depends": "exact", "budget": "exact", "placement": "exact" },
  "evaluation": { "environment": "prod", "roots": [], "closure": [] },
  "verdict":   "clean | law_failed",
  "artifact_digest": "<digest over entire document>"
}
```

Key artifact sections:

- **`shape_hash` vs. `artifact_digest`**: `shape_hash` hashes only the structural model half (`sorts`, `relations`, `groups`, `labels`, `phases`, `seeds`, `effects`, `supervision`, `unknowns`, `endpoint_identity`). `artifact_digest` hashes the entire JSON document to prevent tampering. Both `hale topology graph` and `hale fleet check` verify `artifact_digest`, `shape_hash`, `law_digest`, and `inputs_digest` before admitting an artifact.
- **`law.groups[*].fns`** (schema 1.22): each group's function-grain membership as the reachability judgment reads it: a locus member's functions, the function members, the functions of a stdlib module loaded on demand, less a set difference's excluded functions. The claim view highlights these.
- **`listens`** (schema 1.23, unhashed): every site where a declaration builds a listening transport, with its owner, the address as the checker read it — `host`, `unix`, or `unknown` with the reason — and whether that is loopback. Absent when the program builds none. The `require_listens` law row (`"class": "loopback"`) is judged over these.
- **`builds`** (schema 1.24, unhashed): every site where a declaration constructs a struct or locus value — a literal, or a field assignment through a receiver the walk typed (`how`) — with its owner, the type as resolved (`type`, with `opaque` marking a standard-library locus; or `unknown` with what was written), the fields it sets, and for a site in a locus param's default that param (`default_of`). Stated when the program has a `forbid builds` law, absent otherwise. The `forbid_builds` law row (its `type` and `fields`) is judged over these.
- **`flows`** (schema 1.25, unhashed): each declaration's data-dependence graph — its values (`nodes`: a `param`, `self`, `ret`, a call's `arg`, `recv` and `result`, a field `read`, a `value`, a `store`; with the named types each holds, or `untyped`, a read's receiver and field, a store's note), its call sites and their callees (`calls`: `fn`, `outside` by its path, or `unknown` with why), and its explicit dependences (`edges`). Stated when the program has a `forbid flows` law, absent otherwise. The `forbid_flows` law row (its `source`, `field` and `sinks`) is judged over these.
- **`calls_via_stdlib`**: Collapses any user-to-user call path traversing standard library internals into a single contracted edge so external artifact verifiers can replay reachability without stdlib source.
- **`lowered`**: Records every function-level `@effects`, `@budget`, and `@phase_effects` contract in its equivalent relational claim form alongside top-level `claims`.

---

## Related Reference

- **Specification**: [`spec/verification.md § Claims`](https://github.com/hale-lang/hale/blob/main/spec/verification.md).
- **Reusable Claimsets**: [Constitutions](./constitutions.md).
- **Program Model**: [The Model](./the-model.md).
- **Multi-Binary Fleet Claims**: [Multi-Binary Services](./services/multi-binary.md#multi-binary-verification-fleet-locus).
