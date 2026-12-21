//! `hale doc`'s pages for what the language has built in and no `.hl`
//! declaration states: the `@form`s, `@repo`, `api::serve`, the transports
//! and the hubs (downstream handoff: agents read the compiler's binary for
//! these). They join the `std::` reference as one group, so `hale doc Hub`,
//! `hale doc @repo` and `hale doc ring_buffer` find them.
//!
//! Each page is short and carries one whole program. What could drift is
//! held by `crates/hale-cli/tests/doc_topics.rs`: every example is checked
//! by the compiler, a form's methods are the `--sigs` table's
//! (`doc_sigs::form_surface`) and its example calls each of them, and a
//! transport's fields are its library locus's params.

use super::doc::{DocEntry, DocMember};

/// The group the pages are listed under.
pub(crate) const GROUP: &str = "built into the language";

pub(crate) struct Topic {
    /// How a program writes it, and the entry's name.
    pub(crate) name: &'static str,
    /// The other words that find it, its library path among them.
    pub(crate) words: &'static [&'static str],
    pub(crate) signature: &'static str,
    pub(crate) doc: &'static str,
    /// A whole program.
    pub(crate) example: &'static str,
    /// The `@form` whose methods it lists.
    pub(crate) form: Option<&'static str>,
}

impl Topic {
    pub(crate) fn entry(&self) -> DocEntry {
        let members = self
            .form
            .and_then(super::doc_sigs::form_surface)
            .unwrap_or_default()
            .iter()
            .map(|m| DocMember { signature: m.to_string(), doc: String::new() })
            .collect();
        DocEntry {
            kind: "builtin",
            name: self.name.to_string(),
            signature: self.signature.trim().to_string(),
            doc: format!("{}\n\n```hale\n{}\n```", self.doc.trim(), self.example.trim()),
            members,
        }
    }

    /// Whether the query `q` names this page: its name or one of its words,
    /// case aside, a leading `@` optional.
    pub(crate) fn named(&self, q: &str) -> bool {
        let q = q.trim_start_matches('@');
        self.name.trim_start_matches('@').eq_ignore_ascii_case(q) || self.words.iter().any(|w| w.eq_ignore_ascii_case(q))
    }
}

/// The page a library declaration's path has instead of an entry of its
/// own: its literal takes fields the compiler reads (`codec:`, `hubs:`,
/// `as:`) and its params hold ones the compiler writes.
pub(crate) fn covers(path: &str) -> bool {
    TOPICS.iter().any(|t| t.words.contains(&path))
}

pub(crate) const TOPICS: &[Topic] = &[
    Topic {
        name: "@form",
        words: &["form", "forms", "collection", "collections"],
        signature: "@form(vec | hashmap | set | ring_buffer, cap = N | heap | lru_cache, cap = N)",
        doc: r#"
A collection is a locus: `@form(F)` on a locus with one `capacity` slot gives
it F's storage and methods. The methods are written for you and called on the
instance (`self.jobs.get(id)`); `len` is a method too, never `len(self.jobs)`.

| form | slot | holds |
|---|---|---|
| `@form(vec)` | `heap items of T` | a growable list, by index |
| `@form(hashmap)` | `pool entries of T indexed_by k` | records by a key field |
| `@form(set)` | `pool items of T indexed_by k` | membership by a key field |
| `@form(ring_buffer, cap = N)` | `pool events of T` | a fixed queue, oldest first |
| `@form(heap)` | `heap jobs of T ordered_by min f` (or `max f`) | a priority queue |
| `@form(lru_cache, cap = N)` | `pool entries of T indexed_by k` | the N records used last |

A key is an `Int` or a `String` field, or one laid out as them (a `distinct`,
a range, a quantity). Only a vec (`for x in v.items`) and a hashmap
(`for e in m.entries`) are iterated. A method marked `fallible` needs an `or`;
the others refuse one. Each form has its own page: `hale doc ring_buffer`.
"#,
        example: r#"
type Job { id: Int; title: String; }

@form(hashmap)
locus Jobs { capacity { pool entries of Job indexed_by id; } }

main locus App {
    params { jobs: Jobs = Jobs { }; }
    run() {
        self.jobs.set(Job { id: 1, title: "sweep" });
        let job = self.jobs.get(1) or Job { id: 0, title: "none" };
        println(job.title, " of ", self.jobs.len());
        for e in self.jobs.entries { println(e.id); }
    }
}
fn main() { App { }; }
"#,
        form: None,
    },
    Topic {
        name: "@form(vec)",
        words: &["vec"],
        signature: "@form(vec) locus L { capacity { heap items of T; } }",
        doc: r#"
A growable list. `for x in v.items` walks it. `sort()` is for cells of `Int`,
`Float` or `String`; `sort_by` takes a `fn(T, T) -> Bool` that says whether the
first comes before the second.
"#,
        example: r#"
@form(vec)
locus Names { capacity { heap items of String; } }

fn shorter(a: String, b: String) -> Bool { return len(a) < len(b); }

main locus App {
    params { names: Names = Names { }; }
    run() {
        self.names.push("grace");
        self.names.push("ada");
        self.names.set(0, "barbara") or discard;
        self.names.sort();
        self.names.sort_by(shorter);
        self.names.sort_desc_by(shorter);
        let first: String = self.names.get(0) or "";
        for n in self.names.items { println(n, " ", first); }
        let last: String = self.names.pop() or "";
        self.names.truncate(1);
        self.names.clear();
        println(last, " ", self.names.len(), " ", self.names.is_empty());
    }
}
fn main() { App { }; }
"#,
        form: Some("vec"),
    },
    Topic {
        name: "@form(hashmap)",
        words: &["hashmap", "map"],
        signature: "@form(hashmap) locus L { capacity { pool entries of T indexed_by k; } }",
        doc: r#"
Records by one of their own fields. `set(value)` inserts, or replaces the
record of that key. `for e in m.entries` walks it once, in no stated order;
`key_at(i)` and `entry_at(i)` index the table in that order. `bump(key)` adds
one to the counter of a record that is its key and one `Int`, and is there
only for such a record. A map several pools write takes a `sync`:
`@form(hashmap, sync = serialized | striped | lockfree)`.
"#,
        example: r#"
type Hits { path: String; n: Int; }

@form(hashmap)
locus Counts { capacity { pool entries of Hits indexed_by path; } }

main locus App {
    params { counts: Counts = Counts { }; }
    run() {
        self.counts.set(Hits { path: "/", n: 1 });
        self.counts.bump("/");
        let hits = self.counts.get("/") or Hits { path: "/", n: 0 };
        let key: String = self.counts.key_at(0) or "";
        let same = self.counts.entry_at(0) or Hits { path: "", n: 0 };
        for e in self.counts.entries { println(e.path, " ", e.n); }
        println(hits.n, " ", key, " ", same.n, " ", self.counts.has("/x"));
        self.counts.remove("/") or discard;
        println(self.counts.len(), " ", self.counts.is_empty());
    }
}
fn main() { App { }; }
"#,
        form: Some("hashmap"),
    },
    Topic {
        name: "@form(set)",
        words: &["set", "hashset"],
        signature: "@form(set) locus L { capacity { pool items of T indexed_by k; } }",
        doc: r#"
Membership by a key field. `insert` takes the record, `contains` and `remove`
its key. It is not iterated: keep a hashmap when the members are walked.
"#,
        example: r#"
type Seen { id: String; }

@form(set)
locus SeenSet { capacity { pool items of Seen indexed_by id; } }

main locus App {
    params { seen: SeenSet = SeenSet { }; }
    run() {
        self.seen.insert(Seen { id: "a1" });
        let known: Bool = self.seen.contains("a1");
        self.seen.remove("a1") or discard;
        println(known, " ", self.seen.len(), " ", self.seen.is_empty());
    }
}
fn main() { App { }; }
"#,
        form: Some("set"),
    },
    Topic {
        name: "@form(ring_buffer)",
        words: &["ring_buffer", "ring", "ringbuffer"],
        signature: "@form(ring_buffer, cap = N) locus L { capacity { pool events of T; } }",
        doc: r#"
A fixed queue of N, oldest out first. `push` answers `false` when it is full
and keeps what it holds; to keep the newest instead, `pop` before pushing.
It is not iterated or indexed, and has no `is_empty`: `pop` fails with
`EmptyError` when there is nothing.
"#,
        example: r#"
type Event { what: String; }

@form(ring_buffer, cap = 64)
locus Recent { capacity { pool events of Event; } }

main locus App {
    params { recent: Recent = Recent { }; }
    fn note(what: String) {
        if self.recent.is_full() { self.recent.pop() or discard; }
        let kept: Bool = self.recent.push(Event { what: what });
        if !kept { println("full"); }
    }
    run() {
        self.note("started");
        println(self.recent.len());
    }
}
fn main() { App { }; }
"#,
        form: Some("ring_buffer"),
    },
    Topic {
        name: "@form(heap)",
        words: &["heap", "priority_queue"],
        signature: "@form(heap) locus L { capacity { heap jobs of T ordered_by min f; } }",
        doc: r#"
A priority queue: `pop` and `peek` answer the record whose field `f` is least
(`ordered_by min f`) or greatest (`ordered_by max f`). It is not iterated:
drain it with `pop`.
"#,
        example: r#"
type Job { name: String; due: Int; }

@form(heap)
locus Queue { capacity { heap jobs of Job ordered_by min due; } }

main locus App {
    params { queue: Queue = Queue { }; }
    run() {
        self.queue.push(Job { name: "later", due: 9 });
        self.queue.push(Job { name: "soon", due: 1 });
        let next = self.queue.peek() or Job { name: "", due: 0 };
        println(next.name, " of ", self.queue.len());
        while !self.queue.is_empty() {
            let job = self.queue.pop() or Job { name: "", due: 0 };
            println(job.name);
        }
        self.queue.clear();
    }
}
fn main() { App { }; }
"#,
        form: Some("heap"),
    },
    Topic {
        name: "@form(lru_cache)",
        words: &["lru_cache", "lru", "cache"],
        signature: "@form(lru_cache, cap = N) locus L { capacity { pool entries of T indexed_by k; } }",
        doc: r#"
The N records used last, by a key field. `put` past N drops the one unused
longest; `get` counts as a use and `contains` does not; `remove` answers the
record it took. A locus may declare `fn on_evict(k: K, v: T)`, called with
each record `put` drops. It is not iterated: what must be found by anything
but its key needs a second index.
"#,
        example: r#"
type Page { url: String; body: String; }

@form(lru_cache, cap = 100)
locus Pages {
    capacity { pool entries of Page indexed_by url; }
    fn on_evict(k: String, v: Page) { println("dropped ", k, " ", len(v.body)); }
}

main locus App {
    params { pages: Pages = Pages { }; }
    run() {
        self.pages.put(Page { url: "/", body: "home" });
        let hit: Bool = self.pages.contains("/");
        let page = self.pages.get("/") or Page { url: "/", body: "" };
        let taken = self.pages.remove("/") or page;
        println(hit, " ", taken.body, " ", self.pages.len());
    }
}
fn main() { App { }; }
"#,
        form: Some("lru_cache"),
    },
    Topic {
        name: "@repo",
        words: &["repo", "repository", "repositories"],
        signature: "@repo(T) locus L { get; create; put; remove }",
        doc: r#"
Marks the locus where records of `T` live, and checks its shape. You write the
storage; the compiler holds you to this:

- `T` is a record declared in the same seed, with exactly one field tagged
  `` `db:"name,key"` ``; `K` below is that field's type.
- Four methods, all failing with one error type `E`: `get(id: K) -> T`,
  `create(o: T) -> T`, `put(id: K, o: T) -> T` and `remove(id: K)`. Others are
  allowed.
- Every method declares one state class: `@effects(is: { reads(T) })`, or
  `creates`, `writes`, `deletes`, `mutates`.
- Every class but `reads` also takes `@idempotent` or `@not_idempotent`;
  `reads` takes neither.

It is accepted only in the program's own seed, not in an imported one. To
serve it, put it behind a locus whose fns an `api` names, not in the `api`
itself.
"#,
        example: r#"
type JobId = distinct Int;
type Job { id: JobId `db:"id,key"`; title: String; }
type JobError = enum { @not_found Missing, @conflict Exists };

@form(hashmap)
locus JobTable { capacity { pool entries of Job indexed_by id; } }

@repo(Job)
locus Jobs {
    params { table: JobTable = JobTable { }; }
    @effects(is: { reads(Job) })
    fn get(id: JobId) -> Job fallible(JobError) {
        return self.table.get(id) or fail JobError::Missing;
    }
    @effects(is: { creates(Job) }) @idempotent
    fn create(o: Job) -> Job fallible(JobError) {
        if self.table.has(o.id) { fail JobError::Exists; }
        self.table.set(o);
        return o;
    }
    @effects(is: { writes(Job) }) @idempotent
    fn put(id: JobId, o: Job) -> Job fallible(JobError) {
        self.table.set(o);
        return o;
    }
    @effects(is: { deletes(Job) }) @idempotent
    fn remove(id: JobId) fallible(JobError) {
        self.table.remove(id) or fail JobError::Missing;
    }
}

main locus App {
    params { jobs: Jobs = Jobs { }; }
    run() {
        self.jobs.create(Job { id: JobId(1), title: "sweep" }) or discard;
    }
}
fn main() { App { }; }
"#,
        form: None,
    },
    Topic {
        name: "api::serve",
        words: &["serve", "api", "exposure", "api::Exposure", "std::api::Exposure"],
        signature: "api::serve(Surface, transport, as: \"name\", receivers: { L: self.l }, bound: N, on_full: refuse) -> api::Exposure",
        doc: r#"
Serves an `api` block over a transport. It is written as a param of a locus
that holds the receivers: `web: api::Exposure = api::serve(…);`.

- The surface is an `api` block: a row is `rpc Locus::fn;`, with
  `requires: [role]` for a role and `at "GET /path/{field}"` for a REST route.
  A path parameter is the request record's field of that name.
- The transport is `http::Rest`, `http::Rpc`, `mcp::Rpc`, `grpc::Rpc` or
  `unix::Rpc`, or a hub (`self.hub`). Each has its own page.
- `as:` names the exposure, once in the program.
- `bound:` and `on_full: refuse` are required: how many requests it holds
  unanswered before it refuses one.
- `receivers:` binds each locus type the rows name to an instance. It may be
  left out for a type the locus holds exactly one of.

Params are built in order, so the receivers and the bearer source come before
the exposure. `hale check --api` prints what a program serves.
"#,
        example: r#"
type Ask { name: String; }
type Reply { text: String; }

locus Greeter { fn greet(a: Ask) -> Reply { return Reply { text: "hello " + a.name }; } }

api Public { rpc Greeter::greet; }

main locus App {
    params {
        greeter: Greeter = Greeter { };
        sock: api::Exposure = api::serve(
            Public,
            unix::Rpc { path: "/tmp/greeter.sock" },
            as: "sock",
            receivers: { Greeter: self.greeter },
            bound: 16,
            on_full: refuse,
        );
    }
    run() { std::api::run_until_stopped(self.sock); }
}
fn main() { App { }; }
"#,
        form: None,
    },
    Topic {
        name: "http::Rest",
        words: &["rest", "std::api::http::Rest"],
        signature: "http::Rest { bind: \"host:port\", principals: self.bearer, codec: json, roles:, anonymous:, cors:, fallback:, hubs:, max_request_bytes: }",
        doc: r#"
An `api` over HTTP, each row at its own method and path.

- `bind` and `principals` (a `std::api::BearerSource`) are required.
- `codec: json` is the one codec, and the default.
- `roles:` is a `std::api::RoleSource`, asked when a row has `requires:`.
- `anonymous: "name"` lets in a request with no `Authorization` under that
  name; without it such a request is `401`.
- `cors: "https://a.example,https://b.example"` lists browser origins.
- `fallback: self.site` is a `std::http::Handler` for every path no row serves
  (pages, assets, event streams); mark its `handle` `@unbounded`. It guards itself: the bearer, the roles and
  `cors` are the rows'.
- `hubs: [("/ws", self.hub)]` mounts a `ws::Hub` on this listener. It is a list
  of pairs, and that hub has no `bind:`.
- `max_request_bytes:` caps a body; it is 1 MiB unless you say.

A row with no `at` is `POST /call/Locus::fn`. The transport answers `404`,
`405` with `Allow`, `415` for a body that is not JSON, and `HEAD` of a `GET`
row with the head alone. Put the exposure and its `fallback` on one
`where async_io` pool.
"#,
        example: r#"
type Note { id: Int; text: String; }
type NoteKey { id: Int; }

locus Notes {
    fn create(n: Note) -> Note { return n; }
    fn read(k: NoteKey) -> Note { return Note { id: k.id, text: "a note" }; }
}

api Public {
    rpc Notes::create at "POST /notes" status: 201;
    rpc Notes::read at "GET /notes/{id}";
}

locus Site {
    @unbounded
    fn handle(req: std::http::Request) -> std::http::Response {
        return std::http::Response { status: 200, content_type: "text/html", body: req.path };
    }
}

main locus App {
    params {
        notes: Notes = Notes { };
        site: Site = Site { };
        bearer: std::api::NoBearer = std::api::NoBearer { };
        web: api::Exposure = api::serve(
            Public,
            http::Rest {
                bind: "127.0.0.1:8080",
                codec: json,
                principals: self.bearer,
                anonymous: "public",
                fallback: self.site,
            },
            as: "web",
            receivers: { Notes: self.notes },
            bound: 64,
            on_full: refuse,
        );
    }
    placement {
        web: cooperative(pool = edge) where async_io;
        site: cooperative(pool = edge) where async_io;
    }
    run() { std::api::run_until_stopped(self.web); }
}
fn main() { App { }; }
"#,
        form: None,
    },
    Topic {
        name: "http::Rpc",
        words: &["rpc", "std::api::http::Rpc"],
        signature: "http::Rpc { bind: \"host:port\", principals: self.bearer, codec: json, roles:, cors: }",
        doc: r#"
An `api` over HTTP as calls: `POST /call/Locus::fn` with the request record as
the JSON body. `bind` and `principals` (a `std::api::BearerSource`) are
required; every request needs a bearer, as there is no `anonymous:`. Use
`http::Rest` for routes, a fallback or anonymous callers.
"#,
        example: r#"
type Ask { name: String; }
type Reply { text: String; }

locus Greeter { fn greet(a: Ask) -> Reply { return Reply { text: "hello " + a.name }; } }

api Public { rpc Greeter::greet; }

locus Tokens {
    fn principal(token: String) -> std::api::Principal {
        let name = if token == std::env::var("TOKEN") && len(token) > 0 { "owner" } else { "" };
        return std::api::Principal { mode: "bearer", name: name };
    }
    fn refused() -> String { return "no such token"; }
}

main locus App {
    params {
        greeter: Greeter = Greeter { };
        bearer: Tokens = Tokens { };
        web: api::Exposure = api::serve(
            Public,
            http::Rpc { bind: "127.0.0.1:8080", codec: json, principals: self.bearer },
            as: "web",
            receivers: { Greeter: self.greeter },
            bound: 64,
            on_full: refuse,
        );
    }
    run() { std::api::run_until_stopped(self.web); }
}
fn main() { App { }; }
"#,
        form: None,
    },
    Topic {
        name: "mcp::Rpc",
        words: &["mcp", "rpc", "std::api::mcp::Rpc"],
        signature: "mcp::Rpc { bind: \"host:port\", principals: self.bearer, roles:, origins:, max_request_bytes: }",
        doc: r#"
An `api` as a Model Context Protocol server: JSON-RPC 2.0 at `POST /mcp`, one
tool per row, named `Locus__fn`.

- `bind` and `principals` (a `std::api::BearerSource`) are required. There is
  no `anonymous:`, and `std::api::NoBearer` refuses every request, so write a
  bearer source.
- `origins:` lists the browser origins allowed, as `cors` does; a request with
  no `Origin` is not asked.
- `max_request_bytes:` caps a body; it is 1 MiB unless you say.

A `///` comment on a row's fn is its tool's description.
"#,
        example: r#"
type Ask { city: String; }
type Weather { summary: String; }

locus Forecast {
    /// The weather in a city, in a sentence.
    fn today(a: Ask) -> Weather { return Weather { summary: "clear in " + a.city }; }
}

api Tools { rpc Forecast::today; }

locus Tokens {
    fn principal(token: String) -> std::api::Principal {
        let name = if token == std::env::var("TOKEN") && len(token) > 0 { "agent" } else { "" };
        return std::api::Principal { mode: "bearer", name: name };
    }
    fn refused() -> String { return "no such token"; }
}

main locus App {
    params {
        forecast: Forecast = Forecast { };
        bearer: Tokens = Tokens { };
        tools: api::Exposure = api::serve(
            Tools,
            mcp::Rpc { bind: "127.0.0.1:8090", principals: self.bearer },
            as: "tools",
            receivers: { Forecast: self.forecast },
            bound: 16,
            on_full: refuse,
        );
    }
    run() { std::api::run_until_stopped(self.tools); }
}
fn main() { App { }; }
"#,
        form: None,
    },
    Topic {
        name: "unix::Rpc",
        words: &["unix", "rpc", "std::api::unix::Rpc"],
        signature: "unix::Rpc { path: \"/run/app.sock\", roles: }",
        doc: r#"
An `api` over a Unix socket, one JSON object per line. The caller is the peer
the kernel names (`uid:<n>`), so there is no `principals:`; the field is
`path:`, not `bind:`. A stale socket file is replaced, and an empty path opens
none.

A request is `{"call": "Locus::fn", "payload": {…}, "id": 1}`, or
`{"describe": true}` for what the caller may call; `id` is optional and comes
back with the reply.
"#,
        example: r#"
type Ask { name: String; }
type Reply { text: String; }

locus Admin { fn ping(a: Ask) -> Reply { return Reply { text: "pong " + a.name }; } }

api Ops { rpc Admin::ping; }

main locus App {
    params {
        admin: Admin = Admin { };
        ops: api::Exposure = api::serve(
            Ops,
            unix::Rpc { path: "/tmp/app-admin.sock" },
            as: "ops",
            receivers: { Admin: self.admin },
            bound: 16,
            on_full: refuse,
        );
    }
    run() { std::api::run_until_stopped(self.ops); }
}
fn main() { App { }; }
"#,
        form: None,
    },
    Topic {
        name: "intra_process::Rpc",
        words: &[
            "intra_process",
            "in-process",
            "request",
            "reply",
            "std::api::intra_process::Rpc",
            "std::api::intra_process::Client",
        ],
        signature: "intra_process::Rpc { roles: }",
        doc: r#"
An `api` served to the program that holds it: no socket, no listener, nothing
outside the process reaches it. One locus owns a thing (a connection, a file)
and loci that come and go ask it for work with `intra_process::Client {
exposure: "<as>", timeout: 2s }`. The owner runs one call at a time, in the
order they came. When the owner runs on the caller's own thread (all on
`main`, or one pool) the call runs inline, to its answer; otherwise a caller
on an `async_io` pool parks for its answer, and one anywhere else holds its
thread.

`on_full: wait` is this transport's alone: at the bound a call waits for room.
`timeout:` bounds a call from when it is made: one that runs out while it waits
is refused `unavailable` and never runs; one that has started runs on, and its
caller reads `Lost`. `hale check` refuses a program whose calls could wait for
one another (two owners asking each other, main asking an exposure on main
whose owner runs on a pool), and a call made from an `on_failure`.
"#,
        example: r#"
type Work { key: Int; }
type Answer { value: Int; }

locus Store {
    params { total: Int = 0; }
    fn add(w: Work) -> Answer {
        self.total = self.total + w.key;
        return Answer { value: self.total };
    }
}

api Stored { rpc Store::add; }

locus Server {
    params {
        store: Store = Store { };
        api: api::Exposure = api::serve(
            Stored,
            intra_process::Rpc { },
            as: "stored",
            bound: 64,
            on_full: wait
        );
    }
}

locus Asker {
    params {
        db: api::Client = api::client(
            Stored,
            intra_process::Client { exposure: "stored", timeout: 2s },
        );
    }
    run() {
        match self.db.store_add(Work { key: 4 }) {
            StoredStoreAddOutcome::Result(a) -> println("total ", a.value),
            StoredStoreAddOutcome::Refusal(r) -> println("did not run: ", r.reason),
            StoredStoreAddOutcome::Lost(why) -> println("may have run: ", why),
            _ -> println("failed"),
        }
    }
}

main locus App {
    params { server: Server = Server { }; asker: Asker = Asker { }; }
    placement {
        server: cooperative(pool = db) where async_io;
        asker: cooperative(pool = edge) where async_io;
    }
}
fn main() { App { }; }
"#,
        form: None,
    },
    Topic {
        name: "grpc::Rpc",
        words: &["grpc", "rpc", "std::api::grpc::Rpc"],
        signature: "grpc::Rpc { bind: \"host:port\", principals: self.bearer, codec: json, roles: }",
        doc: r#"
An `api` over gRPC: unary calls on cleartext HTTP/2, with no TLS of its own.
`bind` and `principals` (a `std::api::BearerSource`) are required. Protobuf and
`application/grpc+json` are both served, chosen by the request's content type;
`hale check --api --surface NAME --proto` prints the `.proto`.
"#,
        example: r#"
type Ask { name: String; }
type Reply { text: String; }

locus Greeter { fn greet(a: Ask) -> Reply { return Reply { text: "hello " + a.name }; } }

api Public { rpc Greeter::greet; }

locus Tokens {
    fn principal(token: String) -> std::api::Principal {
        let name = if token == std::env::var("TOKEN") && len(token) > 0 { "owner" } else { "" };
        return std::api::Principal { mode: "bearer", name: name };
    }
    fn refused() -> String { return "no such token"; }
}

main locus App {
    params {
        greeter: Greeter = Greeter { };
        bearer: Tokens = Tokens { };
        rpc: api::Exposure = api::serve(
            Public,
            grpc::Rpc { bind: "127.0.0.1:8070", codec: json, principals: self.bearer },
            as: "rpc",
            receivers: { Greeter: self.greeter },
            bound: 64,
            on_full: refuse,
        );
    }
    run() { std::api::run_until_stopped(self.rpc); }
}
fn main() { App { }; }
"#,
        form: None,
    },
    Topic {
        name: "ws::Hub",
        words: &["hub", "ws", "websocket", "std::api::ws::Hub"],
        signature: "ws::Hub { bind: \"host:port\", principals: self.bearer, roles:, as: \"name\" }",
        doc: r#"
Streams bus topics to WebSocket clients. It is a param of the main locus built
by a literal there, and each topic is a row of `bindings`:
`Topic: self.hub requires: [role], bound: N, on_full: drop_old;` (or
`drop_new`). Some locus of the program publishes the topic.

- `principals` is a `std::api::BearerSource`; `as:` names the hub.
- `bind:` is left out when an `http::Rest` mounts it
  (`hubs: [("/ws", self.hub)]`).
- `roles:` is a `std::api::RoleSource`, asked for a row's `requires:`.

A client sends its bearer in the upgrade (`Authorization: Bearer …`, or
`?access_token=…` from a browser), then
`{"type": "subscribe", "topic": "Ticks"}`. It gets
`{"type": "subscribed", …}` or a `refusal`, then
`{"type": "event", "topic": "Ticks", "seq": 1, "payload": {…}}`; a gap in `seq`
is events it was too slow for. A topic is named as it is declared, an imported
one's too. `self.hub.subscribers()`, `.connections()` and `.events()` count,
and `.stop()` closes.
"#,
        example: r#"
type Tick { n: Int; }
topic Ticks { payload: Tick; }

locus Clock {
    params { n: Int = 0; }
    bus { publish Ticks; }
    fn tick() {
        self.n = self.n + 1;
        Ticks <- Tick { n: self.n };
    }
}

locus Tokens {
    fn principal(token: String) -> std::api::Principal {
        let name = if token == std::env::var("TOKEN") && len(token) > 0 { "viewer" } else { "" };
        return std::api::Principal { mode: "bearer", name: name };
    }
    fn refused() -> String { return "no such token"; }
}

main locus App {
    params {
        bearer: Tokens = Tokens { };
        hub: ws::Hub = ws::Hub { bind: "127.0.0.1:9000", principals: self.bearer, as: "ticks" };
        clock: Clock = Clock { };
    }
    bindings {
        Ticks: self.hub requires: [], bound: 64, on_full: drop_old;
    }
    run() {
        while !self.draining {
            self.clock.tick();
            std::time::sleep(1s);
        }
        self.hub.stop();
    }
}
fn main() { App { }; }
"#,
        form: None,
    },
    Topic {
        name: "udp::Hub",
        words: &["hub", "udp", "std::api::udp::Hub"],
        signature: "udp::Hub { bind: \"host:port\", principals: self.bearer, roles:, as: \"name\" }",
        doc: r#"
Streams bus topics as datagrams: a `ws::Hub` with the same fields and the same
`bindings` rows, over UDP. It always has a `bind:`, carries streams only (no
`api` is served over it), and a datagram lost on the way is a gap in `seq`. A
subscriber sends its token in each subscribe:
`{"type": "subscribe", "topic": "Ticks", "id": "a", "token": "…"}`.
"#,
        example: r#"
type Tick { n: Int; }
topic Ticks { payload: Tick; }

locus Clock {
    bus { publish Ticks; }
    fn tick(n: Int) { Ticks <- Tick { n: n }; }
}

locus Tokens {
    fn principal(token: String) -> std::api::Principal {
        let name = if token == std::env::var("TOKEN") && len(token) > 0 { "viewer" } else { "" };
        return std::api::Principal { mode: "bearer", name: name };
    }
    fn refused() -> String { return "no such token"; }
}

main locus App {
    params {
        bearer: Tokens = Tokens { };
        hub: udp::Hub = udp::Hub { bind: "127.0.0.1:9001", principals: self.bearer, as: "ticks" };
        clock: Clock = Clock { };
    }
    bindings {
        Ticks: self.hub requires: [], bound: 64, on_full: drop_old;
    }
    run() {
        self.clock.tick(1);
        self.hub.stop();
    }
}
fn main() { App { }; }
"#,
        form: None,
    },
];
