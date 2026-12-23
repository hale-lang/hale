<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/readme/banner-dark.png">
    <img src="assets/readme/banner-light.png" alt="Hale" width="100%">
  </picture>
</p>

<p align="center">
  <a href="https://github.com/hale-lang/hale/actions/workflows/tests.yml"><img src="https://github.com/hale-lang/hale/actions/workflows/tests.yml/badge.svg" alt="Tests"></a>
  <a href="https://hale-lang.org/docs"><img src="https://github.com/hale-lang/hale/actions/workflows/docs.yml/badge.svg" alt="Docs"></a>
  <a href="./LICENSE"><img src="https://img.shields.io/badge/license-Apache_2.0-blue.svg" alt="License: Apache 2.0"></a>
  <a href="https://llvm.org/"><img src="https://img.shields.io/badge/LLVM-18-red.svg" alt="LLVM 18"></a>
</p>

<h3 align="center">Less language. More compiler.</h3>

<p align="center">
  <a href="./docs/src/getting-started/install.md"><b>Install Hale</b></a> ·
  <a href="./docs/src/tutorial/job-queue.md">Build a job queue</a> ·
  <a href="https://hale-lang.org/docs">Guide</a> ·
  <a href="./crates/hale-codegen/tests/fixtures/examples/">Examples</a> ·
  <a href="#features">Features</a> ·
  <a href="#status-and-limits">Status and limits</a> ·
  <a href="#lean-optional">Lean</a>
</p>

Hale is a general-purpose programming language for everything from small scripts to distributed systems. It compiles to native code and WebAssembly.

You choose which component owns each piece of state, how components exchange typed messages, where they run and which effects they can have, all without a garbage collector or a borrow checker.

[Long-form tour: chat rooms, placement, effects, and fleets](https://github.com/hale-lang/hale/blob/a9e65e8e8571ecfd19c706a3e6afdfb482fb2a8f/README.md)

## Retry the request, not the reply.

**One reply per key, per worker session, if the request is delivered.** That’s how you might describe the service to another engineer. In Hale, you can ask the compiler to check that promise.

Hale calls a component a `locus`. In this [runnable example](./tests/lean/verification/session_keys.hl), the program reads two request IDs from the command line and the gateway sends both twice. The worker keeps a private set of IDs it has answered. Save the following as `worker.hl`.

```hale
type Message { id: Int = 0; }

// Each subscriber accepts every Int ID.
topic Requests {
    payload: Message;
    keyed_by id;
    on_unmatched: fallback;
}

topic Replies {
    payload: Message;
    keyed_by id;
    on_unmatched: fallback;
}

locus Gateway {
    bus { publish Requests; }
    fn send(id: Int) { Requests <- Message { id: id }; }
}

@form(set)
locus Sent {
    capacity { pool items of Message indexed_by id; }
}

locus Worker {
    params { sent: Sent = Sent { }; }

    bus {
        subscribe Requests as handle where key == _;
        publish Replies;
    }

    fn handle(msg: Message) {
        if self.sent.contains(msg.id) { return; }

        Replies <- Message { id: msg.id };
        self.sent.insert(msg);
    }
}

locus Receiver {
    bus { subscribe Replies as complete where key == _; }
    fn complete(msg: Message) { println(msg.id); }
}

main locus Demo {
    params {
        receiver: Receiver = Receiver { };
        worker: Worker = Worker { };
        gateway: Gateway = Gateway { };
    }

    run() {
        let a = std::str::parse_int(std::env::arg(1)) or raise;
        let b = std::str::parse_int(std::env::arg(2)) or raise;
        self.gateway.send(a);
        self.gateway.send(b);
        self.gateway.send(a);
        self.gateway.send(b);
    }

    claims {
        routed: require no_silent_loss(topic Requests);
        replies: require no_silent_loss(topic Replies);

        // Check every delivery history within a single worker session.
        once: require exactly_once(topic Requests, topic Replies, id, session);
    }
}

fn main() { Demo { }; }
```

```sh
hale run worker.hl 83 -7     # prints 83 and -7, each once
hale run worker.hl 43 43     # prints 43 once
hale verify worker.hl        # checks all three claims
```

Hale checks the claims against one [application model](./docs/src/the-model.md). The two `no_silent_loss` claims rule out routes configured to drop messages silently. The last claim covers **every finite interleaving of Int IDs in one worker session**. Each ID gets zero reply publications before delivery and exactly one after a completed delivery. A lost acknowledgment can trigger a retry. Another ID cannot change that count.

This proof assumes live registered routes, serialized handling without reentry, and a private set with enough storage for one entry per distinct ID. A refused attempt has no effect. A successful publication and the following insertion must complete without interruption. The proof counts publications. It does not guarantee that a subscriber prints them or that a request will eventually arrive.

**What if the worker restarts?** Remove `, session` and run `hale verify worker.hl` again. Hale finds a counterexample.

```text
recovery counterexample for any id: deliver, lose acknowledgement,
restart with the private ledger cleared, retry. Two replies are published
```

## Features

- **Language** · [Values and types](./docs/src/basics/values.md) · [functions](./docs/src/basics/functions.md) · [pattern matching](./docs/src/basics/control-flow.md) · [records, enums and sets](./docs/src/everyday/records.md) · [generics](./docs/src/everyday/generics.md) · [fallible calls](./docs/src/basics/fallible.md)
- **Data** · [Strings and bytes](./docs/src/basics/strings.md) · [numbers, money and time](./docs/src/basics/math.md) · [units of measure](./docs/src/units.md) · [collection forms](./docs/src/everyday/collections.md) · [repositories](./docs/src/services/repositories.md)
- **Ownership** · [Loci](./docs/src/services/lifecycle.md) · [parents and children](./docs/src/services/parents-children.md) · [arenas without GC or a borrow checker](./docs/src/systems/memory.md) · [supervision and recovery](./docs/src/services/failure.md)
- **Concurrency** · [Typed topics](./docs/src/services/bus.md) · [requests and replies](./docs/src/services/requests.md) · [thread placement](./docs/src/services/concurrency.md) · [zero-copy messaging](./docs/src/systems/zero-copy-bus.md)
- **Composition** · [Interfaces](./docs/src/services/interfaces.md) · [seams and pipelines](./docs/src/services/seams.md) · [service patterns](./docs/src/services/patterns.md) · [packages and seeds](./docs/src/libraries.md) · [pond libraries](https://github.com/hale-lang/pond)
- **I/O** · [CLI and environment](./docs/src/everyday/cli-config.md) · [files](./docs/src/everyday/files.md) · [JSON](./docs/src/everyday/json.md) · [HTTP](./docs/src/everyday/http.md) · [sockets and TLS](./docs/src/everyday/sockets.md) · [cryptography](./docs/src/everyday/crypto.md)
- **APIs** · [CLI, REST, RPC, MCP and gRPC](./docs/src/services/api.md) · [wire compatibility](./docs/src/services/api-messages.md) · [typed API tutorial](./docs/src/services/build-an-api.md)
- **Architecture** · [Model inspection and diffs](./docs/src/the-model.md) · [effects and budgets](./docs/src/effects.md) · [claims and topology](./docs/src/claims.md) · [constitutions](./docs/src/constitutions.md) · [sealed code and secrets](./spec/semantics.md#sealed-and-a-revealed-secret)
- **Proofs** · [Lean import](./docs/src/claims-as-theorems.md#translating-arithmetic-and-claims-from-lean) · [dependency audits](./docs/src/claims-as-theorems.md#auditing-proof-dependencies) · [proof export](./docs/src/claims-as-theorems.md) · [invariant inference](./docs/src/claims-as-theorems.md#inferring-supporting-invariants) · [proofs for selected native and Wasm code](./docs/src/claims-as-theorems.md#what-is-covered-today) · [runtime model checking](./docs/src/verification.md)
- **Systems** · [Native builds](./docs/src/getting-started/install.md) · [WebAssembly](./docs/src/systems/webassembly.md) · [C interop](./docs/src/systems/binding-c.md) · [zero-allocation paths](./docs/src/systems/performance.md) · [runtime closure checks](./spec/semantics.md#inline-closure-violation)
- **Deployment** · [Fleets and placement](./docs/src/services/multi-binary.md) · [Compose and Kubernetes](./docs/src/reference.md#topology-fleets-observability--editor-servers) · [runtime controls](./docs/src/systems/operations.md) · [Habitat](./docs/src/habitat.md)
- **Observability** · [Logging](./docs/src/everyday/logging.md) · [metrics](./docs/src/everyday/metrics.md) · [probes](./docs/src/everyday/observing.md) · [Iris live inspector](./docs/src/systems/iris.md) · [record and replay](./docs/src/systems/replay.md)
- **DNA** · [Governed applications](./docs/src/dna/index.md) · [workflows](./docs/src/dna/workflow.md) · [schedules](./docs/src/dna/schedules.md) · [sandboxed agents](./docs/src/dna/legs.md) · [review UI](./docs/src/dna/head.md) · [permissions](./docs/src/dna/shaping.md)
- **Tooling** · [Formatter, docs, LSP and MCP](./docs/src/reference.md) · [tests and benchmarks](./docs/src/everyday/testing.md) · [Tree-sitter](https://github.com/hale-lang/tree-sitter-hale) · [coding agent guide](./AGENTS.md)

## Built with Hale

[Depot](https://github.com/hale-lang/depot) for distributed object storage · [Wand](https://github.com/hale-lang/wand) for coding agents · [Voice](https://github.com/hale-lang/voice) for inference

## Status and limits

- **Stability** · Hale is [pre-1.0](./STABILITY.md). Any release can break language or standard library compatibility without a deprecation period. The [changelog](./CHANGELOG.md) lists migrations.
- **Verification** · A proof covers a [specific claim](./docs/src/claims-as-theorems.md#what-is-covered-today) under its assumptions. Lean [relies on Hale](./docs/src/claims-as-theorems.md#who-is-trusted) to extract the model from source. Only selected claims extend to linked native and Wasm code.
- **Performance** · In the [v0.22.0 Linux benchmarks](https://github.com/hale-lang/hale/blob/a9e65e8e8571ecfd19c706a3e6afdfb482fb2a8f/README.md#where-the-language-stands), Hale beat Go on message dispatch but took 1.5× as long for function calls and 9.9× as long for locus creation. [Rerun the benchmarks](https://github.com/hale-lang/bench#reproducing-the-comparative-grid) on your hardware.

## Lean (optional)

Hale can build, run, test and verify your program on its own. You can ask Lean to check the proofs independently or start with a supported Lean definition or theorem and bring it into Hale.

```mermaid
flowchart TD
    input["Supported Lean definitions and theorems"] -.->|Optional import| hale["Hale code + claims"]
    hale -->|hale build| native["Native code"]
    hale -->|hale verify| model["Application model"]
    hale -->|hale build| wasm["WebAssembly"]
    model --> results["Claim results"]
    results -.->|Optional proof check| lean["Lean kernel"]
```

### Check the retry proof

In `worker.hl`, restore `, session` if you removed it. Ask Hale to generate the proof package and check it with Lean.

```sh
hale verify worker.hl --lean worker-proof --lean-derive --check-lean worker-proof
```

Hale generates the third theorem in `worker-proof/Proofs.lean`. The three functions select the ID for the lookup, the reply and the insertion, in that order.

```lean
theorem c_2 : HaleHistory.Keyed.Checked
    (⟨(fun k => k), (fun k => k), (fun k => k)⟩ : HaleHistory.Keyed.Rule) :=
  HaleHistory.Keyed.checked _ (fun _ => rfl) (fun _ => rfl) (fun _ => rfl)
```

In the [checked history](./lean/Verification/KeyedHistory.lean), `c_2.once` counts replies by filtering the shared publication stream. `c_2.other` proves that a step on one key leaves every other key’s observation unchanged. `c_2.recovery` shows precisely what recovery would require in this model. The marker must survive replacement and commit atomically with publication. The example’s in-memory set provides no such durability.

### Start in Lean

In [`addition/main.hl`](./assets/readme/addition/main.hl), Hale translates `Int64.add` into a function and `Int64.add_comm` into a claim that swapping the operands leaves the sum unchanged.

To run the [translation](./docs/src/claims-as-theorems.md#translating-arithmetic-and-claims-from-lean) yourself, use a [source build](./docs/src/getting-started/install.md#3-build-from-source) in a trusted Lake project you’ve already built.

```sh
hale ingest-lean --translate --module Init Int64.add Int64.add_comm -o addition
hale verify addition/main.hl --lean addition-proof --lean-derive --check-lean addition-proof
```

Hale proves this claim from scratch. Lean checks the new proof.

---

<p align="center">
  <a href="./spec/">Specification</a> ·
  <a href="./STABILITY.md">Stability</a> ·
  <a href="https://github.com/hale-lang/papers">Papers</a> ·
  <a href="./CONTRIBUTING.md">Contributing</a> ·
  <a href="https://discord.gg/tDKZM8s3Qm">Discord</a> ·
  <a href="./LICENSE">Apache 2.0</a> ·
  <a href="./NOTICE">Notices</a>
</p>
