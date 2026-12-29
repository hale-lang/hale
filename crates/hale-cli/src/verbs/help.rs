use crate::dna;
use super::fleet::fleet_usage;
use super::model::model_usage;
use crate::topology_graph;
pub(crate) fn usage() {
    eprintln!("hale — Hale language CLI");
    eprintln!();
    eprintln!("Usage:");
    eprintln!("    hale lex   <file.hl>          tokenize and print tokens");
    eprintln!("    hale parse <file.hl>          parse and print the AST");
    eprintln!("    hale init  [dir]              bootstrap a project (hale.toml, main.hl, first test)");
    eprintln!("    hale inputs <seed>            every file a build of the seed reads (imports followed)");
    eprintln!("    hale check <file.hl | dir>    parse + typecheck");
    eprintln!("        [--dump-topology[=<path>]] [--check-topology[-shape] <path>]");
    eprintln!("        [--dump-effects-manifest] [--json] [--workspace]");
    eprintln!("        (`hale check --help` for all)");
    eprintln!("    hale verify <file.hl | dir>   check + FAIL on any advisory (discipline gate)");
    eprintln!("    hale ingest-lean [--fold-imports] <dump.jsonl | --module NAME> THEOREM -o DIR");
    eprintln!("    hale ingest-lean [--fold-imports] --package DIR [--artifact FILE] -o DIR");
    eprintln!("    hale ingest-lean --verify-architecture APP ROOT -o NEW_PROOF_DIR");
    eprintln!("    hale ingest-lean --check-architecture PROOF_DIR APP ROOT");
    eprintln!("    hale ingest-lean --translate --module NAME ROOT [ROOT ...] -o DIR");
    eprintln!("    hale ingest-lean --check-translation DIR --module NAME ROOT [ROOT ...]");
    eprintln!("    hale ingest-lean --survey-kernel EXPRESSIONS.jsonl -o NEW_FILE");
    eprintln!("    hale ingest-lean --kernel [--prove] --module NAME ROOT [ROOT ...] -o DIR");
    eprintln!("    hale ingest-lean --check-kernel DIR [--prove] --module NAME ROOT [ROOT ...]");
    eprintln!("    hale topology graph <artifact> render a --dump-topology artifact (svg|mermaid|dot; experimental)");
    eprintln!("    hale model dump <file.hl | dir> derive + print the canonical ApplicationModel (internal; experimental)");
    eprintln!("    hale model diff <a> <b>       semantic diff of two --dump-topology artifacts (--json|--text)");
    eprintln!("    hale deploy render <path>     a program's placement as compose or Kubernetes (never deploys)");
    eprintln!("    hale fleet check|dump|sign    compose topology artifacts across binaries (also attest|keygen)");
    eprintln!("    hale run   <file.hl | dir>    compile + run as a native binary");
    eprintln!("        [--observe[=<port>]] [--dev] [--target-cpu <v>] [--link <lib>] [--csrc <file.c>]");
    eprintln!("        (flags before the target; after it is the program's own argv)");
    eprintln!("    hale build <file.hl | dir>    parse + typecheck + emit native binary");
    eprintln!("        [-o <path>] [--build-record] (`hale build --help` for all)");
    eprintln!("    hale replay <rec> <file|dir>  re-run a LOTUS_OBS_RECORD recording");
    eprintln!("        [--diff: report first divergence, fail on any; per-category coverage on a match]");
    eprintln!("        [--json (with --diff): that verdict + coverage, machine-readable]");
    eprintln!("        [--at <n> | --at <consumer-id>:<ordinal>: SIGSTOP at that consume]");
    eprintln!("        [--feed: inject the recorded ingress tape into (possibly changed) code]");
    eprintln!("        [--allow-unmatched-feed: accept a partially-fed tape]");
    eprintln!("        [--allow-live-effects] [--allow-unverified-model] [--allow-truncated]");
    eprintln!("    hale iris  [port] [artifact]  the embedded observer: attach to LOTUS_OBS=1 processes, serve :8787");
    eprintln!("    hale iris inspect <artifact>  artifact-side inspector (drift / declared-but-silent / law)");
    eprintln!("    hale run --observe <target>   run with LOTUS_OBS=1 and an iris session beside it");
    eprintln!("    hale habitat up | graft <dir> the local habitat, and an organism grafted from it (vendor/dna, dna/, its record)");
    eprintln!("    hale dna upgrade [dir]        re-materialize an organism's vendor/dna for this toolchain");
    eprintln!("    hale habitat migrate [dir]    bring an organism's allocations in the local habitat up and migrate them");
    eprintln!("    hale node  <name>             express a fleet plan's instances on this machine, from the record");
    eprintln!("    hale targets                  the targets this compiler can name, and which it can build");
    eprintln!("    hale test  [file | dir]       compile + run *_test.hl (default: cwd)");
    eprintln!("        [-run <substr>] [--json]");
    eprintln!("    hale bench [file | dir]       run *_bench.hl bench_* fns (default: cwd)");
    eprintln!("        [-run <substr>] [--json]");
    eprintln!("    hale fmt   [file | dir] ...   canonical formatter (default: cwd)");
    eprintln!("        [--check] [--diff] [--stdin]");
    eprintln!("    hale doc   [file | dir]       render the seed's API reference (/// doc comments)");
    eprintln!("        [--sigs] [--json] [-o <path>] [--stdlib: the std:: surface]");
    eprintln!("    hale fetch [repo-root]        fetch git deps from hale.toml into vendor/");
    eprintln!("    hale lsp                      stdio Language Server (diagnostics)");
    eprintln!("    hale mcp                      stdio Model Context Protocol server (agent tools)");
    eprintln!("        [--app <endpoint>: a served exposure's members as tools, read from its description]");
    eprintln!();
    eprintln!("    hale describe <sock|endpoint> short form of `hale api describe` (a bare path is unix:<path>)");
    eprintln!("    hale call  <sock|endpoint> <member> [<json>]  short form of `hale api call` (a bare payload is --json)");
    eprintln!("    hale watch <ws://hub> <topic>  subscribe to a stream, print frames as they arrive");
    eprintln!("    hale admin <endpoint>         a local page over the description, calling through the endpoint");
    eprintln!("        [--port <n>] [--token <t>]");
    eprintln!("    hale api export --surface <S> a surface's bundle: description, OpenAPI, JSON Schema, MCP, digest");
    eprintln!("        [--out <dir> | --check <dir>] [file | dir]");
    eprintln!("    hale api describe <endpoint>  a running program's description for the caller: unix:<path> or http://host:port");
    eprintln!("        [--json] [--bearer <t>]");
    eprintln!("    hale api call <endpoint> <member> drive one member of a running program: --json <payload> or --<field> <value>");
    eprintln!("        [--bearer <t>] [--request-id <id>] [--digest <d>] [--raw]");
    eprintln!();
    eprintln!("    hale --version               print the version, and the embedded DNA source's digest");
    eprintln!("    hale --help                  print this help");
    eprintln!("    hale <command> --help        that command's flags, input shape and output");
}

/// GH #817: one subcommand's usage — what `--help` / `-h` as its
/// first argument prints, before the command parses anything.
///
/// Every command used to answer that question differently, because
/// none of them was answering it: `hale build --help` read the flag
/// as its target (`not a file or directory: --help`), `hale init
/// --help` would have scaffolded a project into a directory of that
/// name, `hale lsp` / `hale mcp` started a server on stdio and
/// waited, and the flag-parsing commands called it an unknown flag
/// (exit 2). Help is the one part of the surface every command has,
/// so it is written in one place.
///
/// Commands whose text already exists somewhere else call it rather
/// than repeat it: a second copy of a flag list is a copy that goes
/// stale.
///
/// Returns `false` for a command this does not answer — `iris` and
/// `dna` parse `--help` themselves further in, and the parser that
/// owns the flags owns their description. A `false` falls through
/// to ordinary dispatch.
pub(crate) fn subcommand_help(cmd: &str) -> bool {
    let text: &str = match cmd {
        // `check` and `verify` have answered `--help` since the
        // v0.15.0 devex review; the pre-pass routes to the same text
        // so there is one description of the flag set.
        "check" | "verify" => {
            check_usage(cmd == "verify");
            return true;
        }
        "deploy" => {
            print!("{}", crate::deploy::usage());
            return true;
        }
        "fleet" => {
            print!("{}", fleet_usage());
            return true;
        }
        "model" => {
            print!("{}", model_usage());
            return true;
        }
        "ingest-lean" => crate::verbs::ingest_lean::USAGE,
        "topology" => {
            print!("{}", topology_graph::usage_text());
            return true;
        }
        "node" => {
            print!("{}", dna::node_usage());
            return true;
        }
        "habitat" => {
            print!("{}", dna::habitat::usage_text());
            return true;
        }
        "lex" => "\
hale lex <file.hl>            tokenize and print the token stream

One file: every token on its own line, with its line:col. Nothing is
parsed, `import` is not followed, and there are no flags.
",
        "parse" => "\
hale parse <file.hl>          parse and print the AST

One file: the parsed `Program`, pretty-printed. Nothing is
typechecked and `import` is not followed — `hale check` is the
command that reads the whole import graph. Takes no flags.
",
        "init" => "\
hale init [dir]               bootstrap a project (default: the current directory)

Writes a `hale.toml` skeleton, a hello-world `main.hl`, a first
`tests/*_test.hl` so `hale test` works from minute one, and a
`.gitignore` covering the build artifact and `vendor/`.

Strictly non-destructive: a file that already exists is reported and
left exactly as it was, so `init` is safe to re-run in a
half-scaffolded directory. Takes no flags.
",
        "inputs" => "\
hale inputs <seed-dir | file.hl>   every file a build of the seed reads

One canonical path per line: the seed's own `.hl` files and every
`.hl` of every directory they import, transitively, resolved exactly
as the compiler resolves them. For anything that must know what a
build depends on without guessing from git — an untracked, ignored
or oddly named source file beside the reviewed ones is compiled all
the same. Takes no flags.
",
        "targets" => "\
hale targets                  the targets this compiler can name

One paragraph per target: its canonical triple, what it is for, and
its tier — naming a target and being able to BUILD it are different
capabilities, so each says which of the two it is. The host's own
target is marked `(host)`. `--list-targets` is the same command.
Takes no flags; `hale build --target <triple>` is what selects one.
",
        "fetch" => "\
hale fetch [repo-root]        fetch the git deps in hale.toml into vendor/

Each `[deps]` entry is cloned into `vendor/<name>/` and its resolved
SHA pinned in `hale.lock`. Default root: the current directory.
Takes no flags.
",
        "run" => "\
hale run <file.hl | dir> [program args...]   compile + run as a native binary

Compiles the target exactly as `hale build` does and execs the
result from a temporary path — there is no interpreter. The target
is one `.hl` file, whose `import` directives are followed, or one
directory, whose `.hl` files are one seed.

The first argument that is not a flag IS the target, so `hale run`'s
own flags go BEFORE it. Everything after the target is the PROGRAM's
argv: `std::env::arg` sees what a built binary run directly would
see.

  --observe                        run the program with LOTUS_OBS=1
                                   and an iris session beside it,
                                   for its lifetime
  --observe=<port>                 the same, the session serving on
                                   <port> (0: one the kernel picks)
                                   instead of 8787

The build options are `hale build`'s, with the same meanings, and
they are part of the execution identity a recording carries: a run
recorded under `--dev` replays only under `hale replay --dev`.

  --target-cpu <native|portable|cpu>  backend CPU tuning (default:
                                   native, this host)
  --dev                            LLVM O1 instead of the O3 default
  --link <name>                    link a system library (repeatable)
  --csrc <file.c>                  compile and link a C source
                                   (repeatable)
  --env <name>                     the deployment target: adopt the
                                   constitution [environments.<name>]
                                   binds
  --target <native>                `run` execs what it builds, so a
                                   target this host cannot execute
                                   (wasm32) is refused; build it
                                   with `hale build --target`
",
        "build" => "\
hale build <file.hl | dir> [flags]   parse + typecheck + emit a native binary

The target is one `.hl` file, whose `import` directives are
followed, or one directory, whose `.hl` files are one seed and one
binary.

The binary lands beside the target unless `-o` says where:

    hale build app.hl    ->  ./app           the basename, minus .hl
    hale build myapp/    ->  myapp/myapp     the directory's own name,
                                             inside it
    hale build myapp/ -o out/bin/myapp
                         ->  out/bin/myapp   exactly that path, its
                                             directories made; for a
                                             wasm build the .wasm is
                                             that path and its loader
                                             (.mjs) sits beside it

Flags may stand on either side of the target — the first argument
that is not a flag is the target, as in `hale check`:

    hale build --dev app.hl   ==   hale build app.hl --dev

  --target <native|wasm32|triple>  which backend emits the artifact
                                   (`hale targets` lists every target
                                   this compiler can name, and says
                                   which it can build). Without it, a
                                   `target wasm { }` declaration
                                   selects wasm32; with it, a
                                   declaration it contradicts is
                                   refused
  --target-cpu <native|portable|cpu>  `native` (the default) tunes to
                                   this host, best speed, for a binary
                                   that runs where it is built;
                                   `portable` builds an artifact for an
                                   unknown machine: x86-64-v3 on
                                   x86-64, generic on aarch64; any other
                                   word is one CPU by LLVM's name
                                   (znver4, neoverse-v2) for a known
                                   machine elsewhere
  -o, --out <path>                 write the artifact to <path> instead
                                   of beside the target (`build` only:
                                   `run` and `replay` execute theirs)
  --verified-command <ordinal>     publish a closed signed print command only
                                   after linked Lean checking, proof audit and
                                   independent replay of this refinement
                                   (implies --build-record)
  --build-record                   also write FILE.build.json beside the
                                   output with tool versions, target
                                   settings and the artifact SHA-256
  --dev                            LLVM O1 instead of the O3 default:
                                   build latency over run speed
  --link <name>                    link a system library (repeatable)
  --csrc <file.c>                  compile and link a C source
                                   (repeatable)
  --env <name>                     the deployment target: adopt the
                                   constitution [environments.<name>]
                                   binds
  --wrap-main                      synthesize the wasm @export entry
                                   from `fn main` (--target wasm32)
  --locality-report                the per-locus working-set table,
                                   on stderr; the build proceeds
  --target-cache <l1|l2|l3>        evaluate each locus against that
                                   cache tier's budget
  --strict                         with --target-cache: an over-budget
                                   locus is a build error, not a
                                   warning
",
        "replay" => "\
hale replay <recording> <file | dir>   re-run a LOTUS_OBS_RECORD recording

The recording is the journal a program wrote under
`LOTUS_OBS_RECORD=<path>`; the program is the code to re-execute it
against. Admission is fail-closed: a recording from different build
inputs, from a different model, or without a clean finalize is
refused unless the matching flag accepts the gap.

  --diff                    report the first divergence from the
                            recording and fail on any; on a match,
                            per-category coverage
  --json                    with --diff: that verdict and coverage,
                            machine-readable
  --at <n>                  SIGSTOP at the n'th consume
  --at <consumer-id>:<n>    ... at that consumer's n'th consume,
                            stable across multi-consumer runs
  --feed                    inject the recorded ingress tape into
                            (possibly changed) code — there is no
                            recorded schedule to compare against, so
                            not with --diff or --at
  --allow-unmatched-feed    with --feed: accept a partially-fed tape
  --allow-live-effects      re-execute although this program can
                            reach the live world (syscall and ffi
                            writes repeat)
  --allow-unverified-model  accept a recording whose execution
                            identity is missing or does not match
                            this compile
  --allow-truncated         replay the recorded prefix of a
                            crash-truncated recording

`replay` recompiles the program, so it takes `hale build`'s options
too — and must be given the ones the recording was made under, since
they are part of the execution identity admission checks:
`--target-cpu`, `--dev`, `--link`, `--csrc`, `--target`. The target
CPU is the exception: without `--target-cpu`, a recording of a
`--target-cpu portable` build is rebuilt at the CPU its identity
names (a build for a named CPU is replayed with that name).
",
        "test" => "\
hale test [file | dir]        compile + run every `*_test.hl` (default: cwd)

Each `_test.hl` file is compiled and run as its own binary, and its
exit status is the verdict. Finding nothing to run is success, not
an error.

Files compile and run in parallel, one worker per available core by
default. The report is the same whatever the job count: results are
printed in sorted file order once every file is done, and each test's
own output stays with its own file.

  -run <substr>   only files whose path contains <substr>
                  (`--run`, `-run=<substr>` and `--run=<substr>` too)
  -j, --jobs <N>  compile and run at most N files at once (`-jN`,
                  `--jobs=N` too); `-j 1` runs them one after another.
                  HALE_TEST_JOBS=N sets the default; the flag wins
  --json          the results as JSON on stdout
",
        "bench" => "\
hale bench [file | dir]       run every `*_bench.hl`'s bench_* fns (default: cwd)

Self-calibrating: each `bench_<name>` fn is run in batches growing x10
until one takes 100 ms, and reports ns/op and allocs/op. A bench takes
no parameter, or one: its fixture, which `fn setup_<name>() -> T` makes
before each batch, outside the timing and the allocation count, and
every call of the batch is handed. A `setup_<name>()` returning nothing
runs before each batch of a parameterless bench, untimed. A
`*_bench.hl` file may not declare `fn main`.

  -run <substr>   only benches whose NAME contains <substr>
  --json          the results as JSON on stdout
",
        "fmt" => "\
hale fmt [file | dir ...]     canonical formatter, in place (default: cwd)

Go-style and zero config. Directories are recursed; `vendor/` and
dot-dirs are skipped. A file that does not lex is reported and
skipped — the formatter never rewrites a file it cannot fully
tokenize.

  --check    do not write: list the files that would change and exit
             1 (the CI gate)
  --diff     do not write: print the before/after for those files
  --stdin    format stdin to stdout (editor integration)
",
        "doc" => "\
hale doc [file | dir]         render the seed's API reference (`///` comments)

Markdown on stdout, one entry per documented declaration of the
seed's `.hl` files.

  --sigs        signatures only: a terse outline of the declarations
                as written, no doc text (with --stdlib too)
  --json        the same items as JSON instead of Markdown
  -o <path>     write to <path> instead of stdout (`--out` too)
  --stdlib      document the `std::` surface instead of a seed
",
        "lsp" => "\
hale lsp                      stdio Language Server (diagnostics)

Speaks LSP over stdin and stdout. No target and no flags: the seed
to check is derived per document from the client's `textDocument`
URIs. Not meant to be run by hand — point an editor at `hale lsp`.
",
        "mcp" => "\
hale mcp [--app <endpoint>]   stdio Model Context Protocol server (agent tools)

Speaks MCP over stdin and stdout, exposing the toolchain to a host
without a shell. No target. Its tools self-exec this binary, so the
compiler an agent drives is the one it is talking to.

`--app <endpoint>` serves a RUNNING program instead: every member of
the exposure's description (for the caller the endpoint names, `--token`
for a bearer) is a tool, its request schema the tool's input schema,
read from the description the exposure serves; a call names the digest
read. An `mcp://host:port` endpoint is an `mcp::Rpc` listener, whose own
`tools/list` is forwarded. `claude mcp add app -- hale mcp --app
/run/app.sock` is the whole setup.
",
        "api" => crate::verbs::api::api_usage(),
        "describe" => "\
hale describe <sock|endpoint> [--json] [--bearer <t>]

The short form of `hale api describe`: the same output, exit codes and
flags (run `hale api --help`). A bare path is `unix:<path>`. A program
that is not running has its description from `hale check --api`.
",
        "call" => "\
hale call <sock|endpoint> <member> [<json> | --<field> <value> ...]

The short form of `hale api call`: the same output, exit codes and
flags (run `hale api --help`). A bare path is `unix:<path>`, and a bare
JSON payload after the member is `--json <payload>`.
",
        "watch" => "\
hale watch <ws://host:port> <topic> [--token <t>]

Subscribes to a stream of a hub and prints every frame as one JSON line
(`subscribed`, then `event`s with their `seq`) until the hub closes the
connection. A refusal, or a subscription that expires or is revoked, is
printed on stderr and the exit code is 1.
",
        "admin" => "\
hale admin <endpoint> [--port <n>] [--token <t>]

Serves a page on 127.0.0.1 (port 7473 by default) over a served
exposure's description: a form per member, a live tail per stream, every
action one request to the endpoint. Nothing is configured; the
description is the page.
",
        _ => return false,
    };
    print!("{}", text);
    true
}

pub(crate) fn check_usage(verify: bool) {
    let cmd = if verify { "verify" } else { "check" };
    let what = if verify {
        "typecheck + analyze; EVERY finding, advisory included, fails \
         the run"
    } else {
        "typecheck + analyze a seed"
    };
    println!("hale {} [flags] <file | dir>    {}", cmd, what);
    println!();
    println!("A directory is ONE seed: the `.hl` files directly inside");
    println!("it are checked together, without recursing. A `*_test.hl`");
    println!("file is not one of them: it is a program of its own, as");
    println!("`hale test` builds it. Flags may appear before or after the");
    println!("target.");
    println!();
    println!("  --workspace                    check EVERY seed under the");
    println!("                                 target, each independently.");
    println!("                                 Skips vendor/, target/ and");
    println!("                                 dot-dirs. Every seed runs even");
    println!("                                 if an earlier one fails. It does");
    println!("                                 NOT connect seeds to each other.");
    println!("                                 Each `*_test.hl` file is then");
    println!("                                 checked as its own program.");
    println!("  --env <name>                   also adopt the constitution that");
    println!("                                 `[environments.<name>]` in hale.toml");
    println!("                                 requires. One entrypoint deployed to");
    println!("                                 two environments is checked twice.");
    println!("  --matrix                       check every (entrypoint, environment)");
    println!("                                 pair the manifest declares. An");
    println!("                                 entrypoint listed in NO environment");
    println!("                                 is an error, not a skip. Cannot be");
    println!("                                 combined with --env, --workspace, or");
    println!("                                 any per-evaluation artifact flag.");
    println!("  --target <native|wasm32|triple>  check for that target, as");
    println!("                                 `hale build --target` builds for it.");
    println!("                                 Without it, a `target wasm {{ }}`");
    println!("                                 declaration selects wasm32, else");
    println!("                                 the host.");
    println!("  --link <lib>                    a library the build would link, held");
    println!("                                 to the target as `hale build` holds it");
    println!("                                 (wasm32 links none); so is every");
    println!("                                 imported package's `[ffi] link`.");
    println!();
    println!("Claims and topology (spec/verification.md):");
    println!("  --dump-topology[=<path>]        emit the topology artifact");
    println!("                                 (JSON; stdout when bare).");
    println!("                                 Observational: it does not");
    println!("                                 change the exit status.");
    println!("  --check-topology <path>         gate on an EXACT artifact");
    println!("                                 snapshot — law, model and");
    println!("                                 provenance. Source motion");
    println!("                                 trips it.");
    println!("  --check-topology-shape <path>   gate on the model identity");
    println!("                                 (`shape_hash`) alone. Immune");
    println!("                                 to comments moving and to");
    println!("                                 claim renames.");
    println!("  --lean <dir>                    write the generated Lean 4 package:");
    println!("                                 the model as a definition, every");
    println!("                                 certified claim a theorem proved from");
    println!("                                 the compiler's certificate (F.69).");
    println!("  --lean-check <dir>              gate: <dir> is a fresh emission,");
    println!("                                 byte for byte, with no file of its");
    println!("                                 own (as `hale fmt --check`).");
    println!("  --check-lean <dir>              gate: the files carry MANIFEST.json's");
    println!("                                 digests and `lake build` accepts every");
    println!("                                 theorem; a refused certificate is a");
    println!("                                 soundness bug, named at the claim.");
    println!("  --lean-derive                   search for standalone and algebraic");
    println!("                                 theorem proofs. With --lean, state the");
    println!("                                 lower rows the model's relations derive");
    println!("                                 from and prove they derive to them");
    println!("                                 (F.69, LN5). Off by default; the kernel");
    println!("                                 sorts every edge, seconds per thousand.");
    println!("  --lean-derive-budget <n|none>   the most rows --lean-derive sorts in");
    println!("                                 the kernel (default 4096); over it the");
    println!("                                 derivation is not stated and the");
    println!("                                 manifest says so.");
    println!("  --lean-artifact <file>          check linked Wasm or direct native");
    println!("                                  ARM64/x86-64 export claims with Lean");
    println!("  --lean-runs-budget <n>          with --lean-derive: the most edges");
    println!("                                 times closure a forbid-reaches");
    println!("                                 theorem's reading over the executions");
    println!("                                 may cost the kernel (default 1000000).");
    println!("  --dump-requirements[=<path>]    emit the requirements artifact:");
    println!("                                 the secrets the program reads");
    println!("                                 (JSON; stdout when bare). Under a");
    println!("                                 `[dna]` manifest, every check warns");
    println!("                                 where they drift from `[dna.secrets]`.");
    println!();
    println!("The API surface (spec/api.md):");
    println!("  --api                           print the inventory: every");
    println!("                                 surface with its digest and rows,");
    println!("                                 every exposure and hub (JSON).");
    println!("  --api --exposure <name> --caller <principal> [--holds <role,...>]");
    println!("                                 print one exposure's description");
    println!("                                 for a caller holding those roles");
    println!("                                 under its role source. <principal>");
    println!("                                 is a name or the JSON principal.");
    println!("  --api --surface <name> --openapi | --json-schema | --mcp | --proto");
    println!("                                 print that form of one surface.");
    println!();
    println!("Effects and budgets:");
    println!("  --dump-effects-manifest         emit the effects manifest");
    println!("  --check-effects-manifest <path> gate on a manifest baseline");
    println!("  --dump-resource-budget          emit the resource budget");
    println!("  --check-resource-budget <path>  gate on a budget baseline");
    println!("  --dump-alloc-summary            emit the allocation summary");
    println!();
    println!("Advisories:");
    println!("  --warn-resource-leak            enable the resource-leak lint");
    println!("  --warn-hot-path                 enable the hot-path allocation lint (an");
    println!("                                 allocation per loop iteration or bus message;");
    println!("                                 `hale verify` and `@hot` fns always check it)");
    println!("  --warn-string-match             suggest a `match` for three or more `if` tests");
    println!("                                 comparing one String with literals (off by");
    println!("                                 default, for `hale verify` too)");
    println!("  --strict-secret                 fail-closed `@secret` containment check");
    println!("  --sealable                      report which loci could be `@sealed`");
    println!("  --flows                         report which locus types are flows, and the");
    println!("                                 `release(c: T)` clause(s) that make each one");
    println!("  --units                         report every quantity's denomination, each");
    println!("                                 narrowing and the policy that discharges it");
    println!("                                 (stdout; one object with --json)");
    println!("  --no-warn-unbounded-alloc       silence the unbounded-alloc lint");
    println!("  --report-unbounded-use          one stdout line per `@unbounded` or");
    println!("                                 `@bounded_by(<name>)` fn or hook:");
    println!("                                 unbounded-use<TAB>path:line<TAB>fn<TAB>survey");
    println!("                                 sites<TAB>hot-path warnings it silences<TAB>");
    println!("                                 `unbounded` or `bounded_by(<name>)`");
    println!("                                 (line = the decorator's; a hook's opens it;");
    println!("                                 the stdlib's the program reaches included,");
    println!("                                 at crates/hale-stdlib/hl/<file>:<line>)");
    println!("  --allow-unowned-subscriber      permit a subscriber with no owner");
    println!("  --json                          machine-readable diagnostics");
}
