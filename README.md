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

Each piece of state has one owner. Components communicate through typed messages. That gives the compiler enough structure to check your architecture the way it checks your types.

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

Hale checks claims against one [application model](./docs/src/the-model.md). You can ask what a function returns and which effects it can reach through other calls. Lean can independently check the proofs Hale finds.

### Start in Hale

In `pricing.hl`, a quote must double its input without making a system call, even indirectly.

```hale
fn quote(x: Int) -> Int { return x + x; }
group quotes = { quote };

main locus Pricing {
    claims {
        doubled: require ensures(all quotes, result == x * 2);
        offline: forbid reaches(quotes, effects(syscall));
    }
}

fn main() { Pricing { }; }
```

```sh
hale verify pricing.hl
```

Change `x + x` to `x + 1` and run it again. Hale gives you a counterexample.

```text
claim `doubled` violated (value): `quote` on [0] returns 1, expected 0
```

Restore the original line. For an independent check of both proofs, you can now ask Lean.

```sh
hale verify pricing.hl --lean pricing-proof --lean-derive --check-lean pricing-proof
```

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
