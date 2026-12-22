# Requests & Replies Inside a Program

A topic tells; a surface asks. When one locus owns something that takes one request at a time (a database connection, a file, a device) and other loci need answers from it, serve its surface inside the program and give the others a client. The caller makes a call, waits, and carries on with the answer, and everything the [API chapter](./api.md) says about a surface holds: the rows, the outcomes, admission, the queue and the receiver's generations.

```hale
type Work { key: Int; }
type Answer { value: Int; }
type DbError { why: String; }

locus Database {
    fn query(w: Work) -> Answer fallible(DbError) {
        if w.key < 0 { fail DbError { why: "negative key" }; }
        return Answer { value: w.key * 2 };
    }
}

api DatabaseApi { rpc Database::query; }

locus Server {
    params {
        db: Database = Database { };
        api: api::Exposure = api::serve(DatabaseApi, intra_process::Rpc { }, as: "db", bound: 64, on_full: wait);
    }
}

locus Request {
    params {
        db: api::Client = api::client(DatabaseApi, intra_process::Client { exposure: "db", timeout: 2s });
    }
    run() {
        match self.db.database_query(Work { key: 21 }) {
            DatabaseApiDatabaseQueryOutcome::Result(a) -> println(to_string(a.value)),
            DatabaseApiDatabaseQueryOutcome::HandlerError(e) -> println("failed: " + e.why),
            DatabaseApiDatabaseQueryOutcome::Refusal(r) -> println("did not run: " + r.reason),
            DatabaseApiDatabaseQueryOutcome::ServerError -> println("the handler violated"),
            DatabaseApiDatabaseQueryOutcome::Lost(why) -> println("may have run: " + why),
        }
    }
}

main locus App {
    params { server: Server = Server { }; request: Request = Request { }; }
    placement {
        server: cooperative(pool = db) where async_io;
        request: cooperative(pool = edge) where async_io;
    }
    run() { std::time::sleep(100ms); }
}

fn main() { App { }; }
```

There is no listener, no port and no socket, and nothing outside the process can reach the exposure.

## One Call at a Time, in Order

The exposure hands each receiver one call at a time, in the order the calls were accepted. The owner's state needs no lock: only one call is ever inside it. `bound:` is how many calls the exposure holds accepted and not yet answered; at the bound, `on_full: wait` makes a caller wait for room, in the order it came (only this transport has it: a caller outside the program cannot be made to wait).

## How a Caller Waits

| the exposure and its receivers | the call |
|---|---|
| on the caller's thread | runs **inline**: admission, the handler and the answer on the caller's stack, before the call returns |
| elsewhere | is handed over; the caller waits for the answer |

A caller on an `async_io` pool parks its coroutine while it waits, and the pool's other work goes on. Anywhere else it holds its thread. The answer wakes it, never a timer. A program that runs only on main can call its own exposure: the call runs inline.

## What a Call Ends In

Every call ends in exactly one outcome, and the outcome says whether the handler ran:

| the caller reads | what happened | the handler ran |
|---|---|---|
| `Result(T)` | it answered | yes |
| `HandlerError(E)` | it failed with its own error | yes |
| `ServerError` | it violated its closure | in part, perhaps |
| `Refusal(r)` | it was refused: the receiver was down, the time passed while it waited, the exposure was stopping, or full under `on_full: refuse` | **no** |
| `Lost(why)` | no usable answer came: the time passed once it had started, or a shutdown abandoned it | perhaps: it may have taken effect |

`timeout:` is measured from the moment a call is made, the wait for room included, and it decides two things: whether the handler may start, and whether its answer is accepted. A call whose time passes before its receiver starts it is refused and never runs. One that had started runs on, and an answer that comes after the deadline is dropped, so the caller reads `Lost`. The caller and the receiver's thread decide between the two with one compare under a lock, so the caller is always told which. A deadline interrupts nothing: an inline call's handler runs on the caller's stack to its end, and the caller reads `Lost` only after it returns. Treat `Lost` as "it may have happened": retry only what is safe to do twice.

## The Exposure Runs With Its Owner

An exposure runs on its receivers' thread. One held by the main locus takes its receivers' placement row, which the compiler writes, so with `db: cooperative(pool = db) where async_io;` the calls run on pool `db` and `main` may ask them and wait. The receivers of one exposure share a thread, a receiver placed `pinned` cannot be bound by an exposure the main locus holds, and a role source is placed with the receivers.

## A Pool of Connections

Bind a list of receivers of one type, and the exposure hands each call to the first free one:

```hale,fragment
main locus App {
    params {
        a: Conn = Conn { url: "postgres://…" };
        b: Conn = Conn { url: "postgres://…" };
        c: Conn = Conn { url: "postgres://…" };
        api: api::Exposure = api::serve(ConnApi, intra_process::Rpc { }, as: "db", receivers: { Conn: [self.a, self.b, self.c] }, bound: 64, on_full: wait);
    }
    placement {
        a: cooperative(pool = db) where async_io;
        b: cooperative(pool = db) where async_io;
        c: cooperative(pool = db) where async_io;
    }
}
```

Calls start in the order they were accepted, and as many run at once as there are receivers. On one `async_io` pool, each connection parks on its own socket and one thread serves them all. A call stays on the connection that started it, so a transaction that is one call runs on one connection. A connection that fails is passed over until it comes back, and the others go on; only when every one is down are queued calls refused.

## Handing a Client Its Exposure

A locus that asks need not name the exposure. It can take an `api::Address`, and whoever builds it says which one:

```hale,fragment
locus Request {
    params {
        at: api::Address = api::Address { };
        db: api::Client = api::client(DatabaseApi, intra_process::Client { exposure: self.at });
    }
}

main locus App {
    params {
        live_api: api::Exposure = api::serve(DatabaseApi, intra_process::Rpc { }, as: "live", …);
        admin_api: api::Exposure = api::serve(DatabaseApi, intra_process::Rpc { }, as: "admin", …);
        live: Request = Request { at: self.live_api };
        admin: Request = Request { at: self.admin_api };
    }
}
```

An address is a plain value that says which exposure, nothing more, so any thread may hold it and pass it on in the literals it writes. `hale check` follows every literal to the exposures an address may be, and refuses one it cannot follow (one read from a message or chosen by an `if`). An address is given in the literal that builds its locus and never written after, so what the check followed is what the call asks.

## A Service Held More Than Once

A library can ship a working service as a locus that holds its own exposure, and a program can hold as many as it needs. Each instance the main locus holds serves an exposure of its own, named by its path:

```hale,fragment
main locus App {
    params {
        live: pq::Server = pq::Server { url: "…" };    // serves `live.db`
        admin: pq::Server = pq::Server { url: "…" };   // serves `admin.db`
        front: Front = Front { at: self.live.api };   // the address of `live.db`
        audit: api::Client = api::client(pq::Query, intra_process::Client { exposure: "admin.db" });
    }
}
```

An address written from `self.live.api` names that instance's exposure. The bare `as:` (`db`) names two and is refused. A holder built any other way more than once (held twice below the main locus, built in a loop or as the program runs) would be two exposures of one name, and is refused.

## No Calls Wait for One Another

Code that waits keeps what it holds: the exposure and the receiver whose handler it runs in, and its thread when it waits by stopping it. `hale check` orders everything held before everything a call needs, over every path through the call graph and every thread placement puts a locus on, and refuses an order with a ring, naming each step:

```text
in-process calls can wait for each other: `Orders::place` holds pool `a` while it asks `stock`, which
needs pool `b`; `Stock::count` holds pool `b` while it asks `orders`, which needs pool `a`. …
```

Place a caller on a pool `where async_io`, where it parks and holds no thread, or tell one of them with a topic. A failure handler and a role source make no in-process call.

## Claims See Through the Call

A client's method reaches the handler its row names, and the role source that admits the call, as direct calls would. So `forbid reaches(askers, secrets)` sees through a call to what the handler touches, and a client of another surface is not blamed for it.

## Routing an Outcome in a Seam

A client's method can be a hop of a [seam](./seams.md). The call's outcome is a set the next hop routes, one method per way the call can end:

```hale,fragment
locus Reply {
    fn answer(a: Answer) -> Int { return a.value; }
    fn failed(e: DbError) -> Int { return -1; }
    fn refused(r: std::api::Refusal) -> Int { return -2; }
    fn server_error(e: std::api::ServerError) -> Int { return -3; }
    fn lost(l: std::api::Lost) -> Int { return -4; }
}

locus Front {
    params {
        db: api::Client = api::client(DatabaseApi, intra_process::Client { exposure: "db", timeout: 2s });
        reply: Reply = Reply { };
    }
    seam ask(w: Work) -> Int { w -> self.db.database_query -> self.reply; }
}
```

`hale check` refuses a `Reply` that misses one. The client runs on the seam's thread and the call crosses to the database's, so this is how a seam reaches work on another pool, checked end to end.

## What It Costs

On an Apple M1, an inline call (caller, exposure and receiver on one thread) takes about 10 µs, a call handed to another pool about 25 µs, and a call to a Postgres store measured about 40 µs over the database's own round trip. A request crosses as JSON, about a tenth of an inline call's cost.

## Specification References

- spec/api.md § The in-process transport
- spec/api.md § Outcomes, § Receiver failure and generations
- spec/semantics.md § Seams
