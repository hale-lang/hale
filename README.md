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
  <a href="#features">Features</a>
</p>

Hale is a general-purpose programming language for everything from small scripts to distributed systems. It compiles to native code and WebAssembly.

*“The gateway can retry a request. The worker should reply exactly once.”*

That’s how you might describe a service to another engineer. It’s also how you write it in Hale. The gateway and worker each own their state. Requests and replies are typed messages. And **“exactly once” is a claim the compiler can check.**

**Lean is entirely optional.** You can build, run, test and verify your programs with Hale alone. For a tour starting with a chat room, see [Hale as a general-purpose language](https://github.com/hale-lang/hale/blob/a9e65e8e8571ecfd19c706a3e6afdfb482fb2a8f/README.md).

## Start with the code or the claim

Write a function in Hale or bring in a theorem from Lean. Change the implementation, keep the claim and ask Hale to prove it again.

```mermaid
flowchart TD
    input["Supported Lean definitions and theorems"] -.->|Optional import| hale["Hale code + claims"]
    hale -->|hale build| native["Native code"]
    hale -->|hale verify| model["Application model"]
    hale -->|hale build| wasm["WebAssembly"]
    model --> results["Claim results"]
    results -.->|Optional proof check| lean["Lean kernel"]
```

Hale checks claims against one [application model](./docs/src/the-model.md), from a function’s return value to the messages exchanged between services. Lean can independently check the proofs Hale finds.

### Can a retry publish two replies?

A gateway sends request `7` twice. One worker handles that key and remembers whether it has replied.

```hale
locus Worker {
    params { sent: Bool = false; }
    bus { subscribe Requests as handle where key == 7; publish Replies; }
    fn handle(msg: Message) {
        if self.sent { return; }
        Replies <- Message { id: 7 } or raise;
        self.sent = true;
    }
}
```

The application declares what must hold across both message routes and the worker’s session.

```hale
claims {
    routed: require no_silent_loss(topic Requests);
    replies: require no_silent_loss(topic Replies);
    once: require exactly_once(topic Requests, topic Replies, id, session);
}
```

<details>
<summary>Full runnable example · Save as <code>worker.hl</code></summary>

```hale
type Message { id: Int = 0; }

topic Requests { payload: Message; subject: "requests"; keyed_by id; on_unmatched: fail; }
topic Replies { payload: Message; subject: "replies"; keyed_by id; on_unmatched: fail; }

locus Gateway {
    bus { publish Requests; }
    fn retry() { Requests <- Message { id: 7 } or raise; }
}

locus Worker {
    params { sent: Bool = false; }
    bus { subscribe Requests as handle where key == 7; publish Replies; }
    fn handle(msg: Message) {
        if self.sent { return; }
        Replies <- Message { id: 7 } or raise;
        self.sent = true;
    }
}

locus Receiver {
    bus { subscribe Replies as complete where key == 7; }
    fn complete(msg: Message) { println(msg.id); }
}

main locus Demo {
    params {
        receiver: Receiver = Receiver { };
        worker: Worker = Worker { };
        gateway: Gateway = Gateway { };
    }
    run() { self.gateway.retry(); self.gateway.retry(); }
    claims {
        routed: require no_silent_loss(topic Requests);
        replies: require no_silent_loss(topic Replies);
        once: require exactly_once(topic Requests, topic Replies, id, session);
    }
}

fn main() { Demo { }; }
```

This is [the retry test](./tests/lean/verification/retry.hl) with two additional routing claims.

</details>

```sh
hale run worker.hl       # prints 7 once
hale verify worker.hl    # checks all three claims
```

The first two claims rule out routes configured to silently drop messages. The third covers **every finite event history in one worker session**. No delivery means no reply. One or more deliveries mean exactly one reply, even if the acknowledgment gets lost.

**What if the worker restarts?** Remove `, session` and run `hale verify` again. Hale finds a counterexample.

```text
recovery counterexample for id=7: deliver, lose acknowledgement,
restart with the private flag cleared, retry. Two replies are published
```

### Check the proof in Lean (optional)

Restore `, session` and ask Hale to generate the proof package and check it with Lean.

```sh
hale verify worker.hl --lean worker-proof --lean-derive --check-lean worker-proof
```

Hale supplies the proof. Here’s the third theorem in `worker-proof/Proofs.lean`, with readable names and the definition of `once` expanded.

```lean
open HaleHistory

def worker : Rule := { initial := false, suppress := true, mark := true, reply := 7 }

theorem retry_guarantees :
    (∀ history : List Event,
      let s := session worker history
      s.replies = (if Event.deliver ∈ history then [7] else []) ∧
      (s.acked = true → s.replies = [7])) ∧
    (∀ p : Storage, recoveryOnce 7 worker p ↔
      p.retains = true ∧ p.atomicCommit = true) :=
  ⟨deduplicated 7, recovery_iff 7⟩
```

The [session proof](./lean/Verification/Histories.lean#L68-L88) uses induction on the event history. The [recovery proof](./lean/Verification/Histories.lean#L132) pinpoints the storage requirement. In this model, the guarantee holds across restarts **if and only if** the sent marker survives a restart and the worker commits it atomically with the reply.

### Start in Lean (optional)

Hale can translate [selected Lean definitions and theorems](./docs/src/claims-as-theorems.md#translating-arithmetic-and-claims-from-lean) into ordinary Hale functions and claims. Try 64-bit addition with a [source build](./docs/src/getting-started/install.md#3-build-from-source) in a trusted Lake project you’ve already built.

```sh
hale ingest-lean --translate --module Init Int64.add Int64.add_comm -o addition
hale verify addition/main.hl --lean addition-proof --lean-derive --check-lean addition-proof
```

In `addition/main.hl`, `Int64.add` becomes a function. `Int64.add_comm` becomes the claim that swapping the operands gives the same result. Hale proves it from scratch. Lean checks the new proof.

`addition/coverage.json` records what translated. A translated claim can still [remain open](./docs/src/claims-as-theorems.md#understanding-an-open-proof).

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
