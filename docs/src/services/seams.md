# Seams

A **seam** is a declarative pipeline inside a locus: a chain of hops, each taking what the one before it produces. A hop is one method, or a whole locus: when a hop produces a [set type](../everyday/records.md#set-types-a--b--c) (`type Inbound = A | B;`), the next hop can be a locus, and the compiler sends each member of the set to the one method that takes it. Instead of writing `match` dispatch glue with catch-all `_` arms, you write a single `->` chain, and the compiler generates statically inlined dispatch while verifying that every member and every error type reaches exactly one target.

A seam is not tied to any protocol: a classifier feeding per-kind handlers, a stage that splits a producer's set across consumers, or a decoder, a domain handler and an encoder are all seams. The example below is that last, most common shape, a protocol edge; the decoder and encoder are ordinary hops like any other.

```hale,fragment
type NewOrder  { id: Int; qty: Int; }
type Cancel    { id: Int; }
type Ack       { id: Int; }
type Reject    { id: Int; why: String; }
type WireError { at: Int; }

type Inbound  = NewOrder | Cancel;
type Outbound = Ack | Reject | WireError;

locus Wire {
    fn decode(frame: String) -> Inbound fallible(WireError) {
        if frame == "cancel" { return Cancel { id: 1 }; }
        if std::str::starts_with(frame, "new ") {
            let qty = std::str::parse_int(frame[4..]) or { fail WireError { at: 4 }; };
            return NewOrder { id: qty * 10, qty: qty };
        }
        fail WireError { at: 0 };
    }
    fn encode(o: Outbound) -> String {
        return match o {
            Ack(a) -> "ack " + to_string(a.id),
            Reject(r) -> "reject " + to_string(r.id) + " " + r.why,
            WireError(e) -> "bad frame at " + to_string(e.at),
        };
    }
}

locus Desk {
    params { open: Int = 0; }
    fn new_order(n: NewOrder) -> Outbound {
        if n.qty > 10 { return Reject { id: n.id, why: "too big" }; }
        self.open = self.open + 1;
        return Ack { id: n.id };
    }
    fn cancel(c: Cancel) -> Outbound {
        self.open = self.open - 1;
        return Ack { id: c.id };
    }
}

locus Counter {
    params { wire: Wire = Wire { }; desk: Desk = Desk { }; }
    seam answer(frame: String) -> String {
        frame
            -> self.wire.decode
            -> self.desk
            -> self.wire.encode;
    }
}

fn main() {
    let c = Counter { };
    println(c.answer("new 3"));
    println(c.answer("new 50"));
    println(c.answer("cancel"));
    println(c.answer("hello"));
    println("open: ", c.desk.open);
}
```

Running this program prints:

```text
ack 30
reject 500 too big
ack 1
bad frame at 0
open: 0
```

## Seam Forms & Hop Types

| Construct | Syntax | Behavior |
|---|---|---|
| **Callable seam** | `seam name(arg: T) -> R { arg -> ...; }` | Generates a callable method `self.name(arg)` on the enclosing locus. |
| **Self-running (closed) seam** | `seam { self.src.next() -> ... -> self.sink.write; }` | Generates the locus's `run()` loop, pulling frames until `!self.draining` is false or the source fails. |
| **Method hop** | `-> self.wire.decode` | Passes the current value directly to the named method. |
| **Locus hop** | `-> self.desk` | Dispatches each variant of an incoming set type (`NewOrder \| Cancel`) to the unique method on `self.desk` whose parameter matches that variant's type. |

## Bidirectional Exhaustiveness Checking

In the example above, `Wire` knows nothing about `Desk`, and `Desk` knows nothing about wire framing. The `seam` connects them and verifies exhaustiveness in both directions at compile time:

1. **Locus hop coverage**: Every member in the set arriving at `self.desk` must match the parameter type of **exactly one** method on `Desk`. If `Desk::cancel` is omitted, compilation fails at `self.desk`:
   ```text
   type error: `self.desk` has no method taking `Cancel`, which reaches it from `self.wire.decode`: every member has one eater
                   -> self.desk
                      ^^^^^^^^^
   ```
   Similarly, if two methods on `Desk` both accept `Cancel`, the compiler rejects the ambiguity naming both methods.
2. **Method hop coverage**: At a method hop (`self.wire.encode`), every member produced by the preceding hop must be a member of the method parameter's set type (`Outbound`).

Adding a new message type to `Inbound` immediately fails compilation at `self.desk` until a corresponding handler method is added. (Note: if a seam has a type error, its generated method is omitted, which will also produce a secondary `"no field answer"` diagnostic at call sites until the seam is fixed.)

## Error Routing in Seams

When a hop in a seam is `fallible(E)` (such as `self.wire.decode` failing with `WireError`), the compiler routes `E` using one of three mechanisms:

| Error Route | Syntax | Behavior |
|---|---|---|
| **Forward into a later hop's set** | Include `E` in a downstream hop's input set (`type Outbound = Ack \| Reject \| WireError;`) | `E` bypasses intermediate hops and enters the first downstream hop that accepts `E` (e.g., `self.wire.encode`), turning the error into an ordinary encoded reply. |
| **End the seam (`or end;`)** | Append `or end;` to the seam block | On a callable seam, makes the seam method `fallible(E)` so callers handle it with `c.answer(frame) or ...`. On a closed seam, terminates the `run()` loop. |
| **Escalate structurally (`or violate`)** | Append `or violate <closure>;` to the seam block | Fires the enclosing locus's `epoch inline` closure `<closure>`, routing a `ClosureViolation` to the parent's `on_failure` hook. See [Failure & Supervision](./failure.md). |

If a hop can fail with `E` and neither a downstream hop's set nor an `or` clause handles `E`, compilation fails:

```text
type error: `self.wire.decode` fails with `WireError`, and no later hop takes it: add `WireError` to a later hop's set, or route it with `or end;` or `or violate <closure>;`
```

## Self-Running Closed Seams

When a seam begins with a source call expression (`self.feed.next()`) and ends with a void sink method (`self.log.write`), it forms a **closed seam** that serves as the locus's `run()` method:

```hale,fragment
type Ended { why: String; }

locus Feed {
    params { at: Int = 0; }
    fn next() -> String fallible(Ended) {
        self.at = self.at + 1;
        if self.at == 1 { return "new 2"; }
        if self.at == 2 { return "junk"; }
        if self.at == 3 { return "cancel"; }
        fail Ended { why: "no more frames" };
    }
}

locus Log {
    fn write(line: String) { println(line); }
}

locus Gateway {
    params { feed: Feed = Feed { }; wire: Wire = Wire { }; desk: Desk = Desk { }; log: Log = Log { }; }
    seam {
        self.feed.next()
            -> self.wire.decode
            -> self.desk
            -> self.wire.encode
            -> self.log.write;
    }
}
```

- **Loop lifecycle**: While `!self.draining` is true, the generated `run()` pulls one item from `self.feed.next()` and executes the chain. When the source fails (`fail Ended`), the loop exits cleanly. (`or end;` and `or violate` apply to failures in hops *after* the source.)
- **Mutually exclusive with `run()`**: Because a closed seam *is* the locus's `run()` phase, declaring both a closed `seam { ... }` and an explicit `run()` on the same locus is a compile error.
- **Flat per-frame memory**: The compiler extracts a single turn of the closed seam (source pull, every hop, sink write) into a helper method called inside the `run()` loop. Any scratch memory allocated while processing a frame is reclaimed at the end of that frame, keeping memory usage flat across long-running streams.

## Single-Tower Constraints & API Integration

Every hop in a seam is compiled as a direct, statically inlined call within a single locus tower: each variant keeps its concrete static type from the hop that produces it to the hop that takes it, without boxing into an unrequested runtime union.

To preserve static single-thread lowering, `hale check` rejects two hop targets:

1. **Interface-typed fields**: The concrete target method of an `interface` field is not known at compile time.
2. **Children placed on a different pool**: Cross-pool communication must go through the [bus](./bus.md) (`Topic <- msg;`) rather than a synchronous seam hop.

### Asking another locus in a seam

A hop may be a method of an `api::Client`. The call's outcome is a set the next hop routes, one method per way the call can end:

```hale
locus Reply {
    fn answer(a: Answer) -> Int { return a.value; }
    fn nope(n: Nope) -> Int { return -1; }                         // the handler's error
    fn refused(r: std::api::Refusal) -> Int { return -2; }         // it did not run
    fn server_error(e: std::api::ServerError) -> Int { return -3; }
    fn lost(l: std::api::Lost) -> Int { return -4; }               // it may have run
}

locus Front {
    params {
        db: api::Client = api::client(Stored, intra_process::Client { exposure: "stored", timeout: 2s });
        reply: Reply = Reply { };
    }
    seam ask(w: Work) -> Int { w -> self.db.store_run_one -> self.reply; }
}
```

`hale check` refuses a `Reply` missing any of the five, as it refuses any uncovered member. The client runs on the seam's thread and the call crosses to the store's, so this is how a seam reaches work on another pool.

> [!NOTE]
> **How `api::serve` Uses Seams**
> When you expose an [API surface](./api.md), the compiler lowers each route into a seam on the receiver locus: a generated decoder parses the HTTP/JSON or gRPC/Protobuf request body into your request type, a hop dispatches to your handler method, and an encoder serializes the response, error, or handler violation status code.

### Specification References

- Seam semantics: `spec/semantics.md` § Seams
- Set types: `spec/types.md` § Set types
- Style guide rules: `spec/styleguide.md` §§ 2.9–2.10

Next: [Service Composition Patterns](./patterns.md).
