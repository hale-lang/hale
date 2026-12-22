# Repositories

A **repository** is a locus annotated with `@repo(T)` that manages authoritative domain records of type `T` (backed by in-memory storage, SQL, or files). Marking a storage locus with `@repo(T)` enforces a standard CRUD signature contract, requires explicit idempotency declarations on every write operation, and propagates typed state effects (`reads(T)`, `writes(T)`, `creates(T)`, `deletes(T)`, `mutates(T)`) through the call graph so architectural `claims { }` can govern data access.

```hale,fragment
type OrderId = Int;
type Order {
    id: OrderId `db:"id,key"`;
    customer: Int;
    total: Int;
}
type OrderError = enum { @not_found Missing, @conflict Exists };

@repo(Order)
locus Orders {
    @effects(is: { reads(Order) })
    fn get(id: OrderId) -> Order fallible(OrderError) { … }

    @effects(is: { creates(Order) }) @idempotent
    fn create(o: Order) -> Order fallible(OrderError) { … }

    @effects(is: { writes(Order) }) @idempotent
    fn put(id: OrderId, o: Order) -> Order fallible(OrderError) { … }

    @effects(is: { deletes(Order) }) @idempotent
    fn remove(id: OrderId) fallible(OrderError) { … }
}
```

> [!NOTE]
> **Program-Local Declaration Rule**
> An `@repo(T)` locus must be declared in the program seed that uses it. Declaring `@repo(T)` inside an imported library module is rejected by `hale check`.

## Record Key Tags (`db:"...,key"`)

The record type `T` passed to `@repo(T)` must declare **exactly one** field tagged with `key` inside its `db:"..."` field tag:

```hale,fragment
type OrderId = Int;
type Order {
    id: OrderId `db:"id,key"`;
    customer: Int;
    total: Int;
}
```

- The type of the `key`-tagged field (`OrderId`) determines the key parameter type required by `get` and `remove` and the first parameter of `put`.
- A record type with zero `key` tags or multiple `key` tags is rejected at compile time at the `@repo(T)` annotation.

## Required CRUD Methods & State Effect Classes

Every `@repo(T)` locus must implement the four standard CRUD methods (`get`, `create`, `put`, `remove`), all sharing a single `fallible(E)` error type. You may also define additional query or mutation methods on the repository (such as `total_of(customer)` or `find_by_customer`), provided each method declares its state effect class.

### State Effect Classes & Idempotency Rules

| Effect Class | Typical Method | Meaning | Idempotency Annotation Required? |
|---|---|---|---|
| `reads(T)` | `get(id: K) -> T fallible(E)` | Reads `T` without modifying repository state. | No |
| `creates(T)` | `create(v: T) -> T fallible(E)` | Inserts a new record `T`. | **Yes** (`@idempotent` or `@not_idempotent`) |
| `writes(T)` | `put(id: K, v: T) -> T fallible(E)` | Writes or replaces record `T` at `id`. | **Yes** (`@idempotent` or `@not_idempotent`) |
| `deletes(T)` | `remove(id: K) fallible(E)` | Deletes record `T` at `id`. | **Yes** (`@idempotent` or `@not_idempotent`) |
| `mutates(T)` | Custom transition (e.g., `increment`) | Modifies `T` where the resulting state depends on prior state (such as a counter increment or guarded state transition). | **Yes** (`@idempotent` or `@not_idempotent`) |

Every method with a write-family effect (`creates(T)`, `writes(T)`, `deletes(T)`, or `mutates(T)`) **must** carry either `@idempotent` or `@not_idempotent`. Omitting the annotation on a write method is a compile error. Proving the law for a caller does not supply a missing annotation.

## Checking immediate retries

Run `hale verify main.hl --lean proof --check-lean proof`. The
`idempotency` array in `proof/MANIFEST.json` reports each resolved
`@idempotent` method, including when the program has no claims block.

Consider an extra method on a repository with an `Int` amount.

```hale,fragment
@effects(is: { mutates(Item) }) @idempotent
fn replace(x: Int) -> Int {
    let old = self.amount;
    self.amount = x;
    return old;
}
```

Starting at 10, two calls to `replace(20)` reply 10 and 20. Both
leave the amount at 20. The proof checks that **every field** stays
the same on the second call for every starting state and request.
Incrementing the amount instead would fail this test even if both
calls replied with the same value. An intervening write changes the
question. This proof gives no exactly-once delivery guarantee.

A `proved` or `refuted` row names a theorem over the projected method.
Check the package before relying on that theorem. An `assumed` row
retains the declaration on trust. This includes fallible CRUD methods,
records, collections and calls into external stores. An `unresolved`
row means the search found neither a proof nor a counterexample. This
report does not change the program's build or the verdict on its claims.

## Effect Propagation, `claims { }`, and Atomicity

Repository effect classes participate in Hale's transitive effect system:

- **Automatic propagation**: Any handler or helper method that calls `self.orders.put(...)` transitively acquires the `writes(Order)` effect without needing a manual annotation.
- **Architectural claims**: You can restrict which components or API surfaces are permitted to modify domain records using `claims { }`:
  ```hale,fragment
  claims {
      forbid reaches(Public, effects(writes(Order)));
  }
  ```
- **Read-only classification**: A method that reaches no write-family effect (`writes`, `creates`, `deletes`, `mutates`) on any `@repo` locus is classified as read-only with respect to authoritative domain state, even if it mutates local scratch buffers or caches.
- **Per-operation atomicity**: Atomicity is scoped to a single repository method call. A handler that calls `get` followed by `put` performs two separate operations, and no multi-repository transactions are implied.
- **Separating validation from storage**: Keep `@repo(T)` loci focused on storage driver mechanics. Put domain validation rules in a wrapper locus that exposes the same method signatures and delegates inward to the `@repo(T)` driver.

## Retrying a setting change

[The settings example](https://github.com/hale-lang/hale/blob/main/tests/lean/verification/settings.hl)
declares an API and calls its handler directly. `Panel::apply` passes a
request through the `commit` seam to its child, an in-memory repository
with one slot. `install` sets the key to 7, clamps the level at zero and
returns the previous level. No network or external store is needed.

| Request | Previous level returned | Level after the write |
|---|---:|---:|
| Set 18 | 0 | 18 |
| Repeat immediately | 18 | 18 |
| Set −9 | 18 | 0 |
| Replay the original request | 0 | 18 |

The second response differs even though the retry leaves all three
stored fields unchanged. The last row shows why an immediate retry
guarantee alone cannot protect a newer write.

Run the example from the repository root with the native driver or
the generated Wasm loader.

```sh
f=tests/lean/verification/settings.hl
hale run "$f"
hale build "$f" --target wasm32 --wrap-main -o retry.wasm
node retry.mjs
hale verify "$f" --lean retry-proof --lean-derive --check-lean retry-proof
```

The two graph claims exclude the declared `creates` and `deletes`
effects. They do allow `mutates`. Changing either exclusion to
`mutates(Setting)` exposes the call from the seam to `install`.
A graph verdict alone cannot establish the state update or the reply.
Look in `retry-proof/MANIFEST.json` under `idempotency`. Follow the
`callee` field of `Panel::apply` to `Panel::commit` and then to
`Register::install`. The generated proofs show that repeating the
handler leaves `store.present`, `store.key` and `store.level` unchanged
after the first request. The reply keeps its own value on each call.

Try replacing `self.key = 7;` with `self.key = self.key + 1;` in
a copy. The package then carries a counterexample for `install`.
Both callers become unresolved. The two graph claims still hold.
A method that prepares the request by reading the child's changing
state would need a separate argument even with a proved child update.

### Replacing the in-memory store

The generic rules in `lean/HaleCore/Language/Retry.lean` spell out the
contract that a replacement driver would need. Identify the resolved
method, its committed operations and the logical state visible to
readers. Each commit must implement the specified state update.
The parent must preserve its other fields and map a repeated request
to the same child input. Under those conditions two consecutive
commits of an idempotent update leave the same observable state.
Physical details such as a journal may change.

These rules require evidence for the driver and for the handler's
projection. Declaring a repository does not supply either. Failure
before commit, retries across intervening writes and recovery after a
restart require additional evidence.

### Further Reading

- Complete in-memory repository example: `tests/hale/repo_memory_test.hl`
- Full specification: [`spec/api.md`](https://github.com/hale-lang/hale/blob/main/spec/api.md) § Repositories

Next: [Tutorial: Build a Typed API](./build-an-api.md).
