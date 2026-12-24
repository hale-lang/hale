"""Build and audit the model packages in tests/lean/verification.

With --linked, use a compiler supporting --lean-artifact to measure native
and Wasm32 packages instead.

Native fixtures are built for `--target-cpu` (default `portable`), so
the counts do not depend on the machine that runs the sweep. Pass
`--target-cpu native` to measure a build tuned for this host.

Run from the repository root with a trusted compiler and Lake installation.
Keep open claims in the denominator. Fall back to the model if the target
profile is unavailable. An emitted package that fails Lean is a hard error.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import shutil
import subprocess


def replay_terms(package, roots):
    """Export the original theorem bodies and replay the term file separately."""
    if not roots:
        raise ValueError("expected a nonempty selection of theorem roots")
    export = package.parent / "proofs.jsonl"
    log = package.parent / "proofs.log"
    with export.open("wb") as output, log.open("wb") as errors:
        subprocess.run(["lake", "env", "leanexport", "Main", "--", *roots],
                       cwd=package, stdout=output, stderr=errors, check=True)

    # A missing constant can produce just the export header and exit
    # successfully. Require an actual theorem body for every named root.
    # Manifest roots are top-level names without namespace components.
    names = {}
    found = set()
    with export.open() as lines:
        for line in lines:
            row = json.loads(line)
            name = row.get("str", {})
            if name.get("pre") == 0:
                names[row["in"]] = name["str"]
            theorem = row.get("thm", {})
            if theorem.get("value") is not None and theorem["name"] in names:
                found.add(names[theorem["name"]])
    missing = set(roots) - found
    if missing:
        raise RuntimeError(f"{export} missing theorem bodies for {sorted(missing)}")

    with log.open("ab") as output:
        for checker, flag in [("leanchecker", "--from-export"), ("lean4lean", "--import")]:
            subprocess.run(["lake", "env", checker, flag, str(export)], cwd=package,
                           stdout=output, stderr=subprocess.STDOUT, check=True)
    if b"PANIC" in log.read_bytes():
        raise RuntimeError(f"Proof export or replay failed, see {log}")
    return len(roots)


def stage(src, work):
    work.mkdir(parents=True)
    shutil.copyfile(src, work / "main.hl")
    # Preserve sibling modules as well as seed directories. A module
    # can import another sibling transitively. Keep the selected entry
    # at main.hl even when the corpus has another file with that name.
    for seed in src.parent.iterdir():
        if seed.is_dir() and any(seed.glob("*.hl")):
            shutil.copytree(seed, work / seed.name)
        elif seed.is_file() and seed.suffix == ".hl" and seed != src and seed.name != "main.hl":
            shutil.copyfile(seed, work / seed.name)


def measure(src, backend, root, hale, cpu, check_terms):
    work = root / backend / src.stem
    stage(src, work)
    target = ["--target", "wasm32"] if backend == "wasm32" else []
    binary = "app.wasm" if target else "app"
    status = {}

    def run(label, *args):
        with (work / (label + ".log")).open("w") as log:
            proc = subprocess.run([hale, *args], cwd=work, stdout=log,
                                  stderr=subprocess.STDOUT, check=False)
        status[label] = proc.returncode
        return proc.returncode == 0

    def audit(label, linked):
        flags = ["--lean-artifact", binary] if linked else []
        # The compiler can reject a claim and still emit a package for
        # the remaining claims. Collect both sets from that manifest.
        run(label, "verify", "main.hl", *target, "--lean-derive", "--lean", label, *flags)
        if not (work / label / "MANIFEST.json").is_file():
            return None
        graph = label + "-audit"
        check = ["--artifact", binary] if linked else []
        if not run(graph, "ingest-lean", "--fold-imports", "--package", label,
                   *check, "-o", graph):
            raise RuntimeError(f"Package audit failed in {work}, see {graph}.log")
        report = json.loads((work / graph / "coverage.json").read_text())
        # A nonzero source verdict with open ordinals is expected. A
        # successful graph audit cannot erase a source failure.
        if status[label] and not report["package"]["open_ordinals"]:
            raise RuntimeError(f"Unexpected verification failure in {work}, see {label}.log")
        replay = run(graph + "-replay", "verify", graph + "/main.hl", "--lean", "replay",
                     "--lean-derive", "--check-lean", "replay")
        if replay:
            graph_manifest = json.loads((work / "replay/MANIFEST.json").read_text())
            policies = {"no_sorry", "no_custom_axiom", "no_native_decide", "no_unsafe", "no_hole",
                        "theories_are_sealed", "horizon_is_quarantined"}
            policies.update(f"layer_{i}_no_upward"
                            for i in range(max(locus["layer"] for locus in report["loci"])))
            names = [row["name"] for row in graph_manifest["theorems"]]
            replay = (set(names) == policies and len(names) == len(policies)
                      and not graph_manifest["not_emitted"])
        terms = replay_terms(work / label, report["roots"]) if check_terms else None
        return dict(report["package"], dependency_policies_checked=replay,
                    replayed_term_roots=terms,
                    declarations=report["reachable_symbols"],
                    flags=report["flagged"], holes=report["holes"])

    report = None
    tuning = [] if target or cpu == "native" else ["--target-cpu", cpu]
    if backend != "model" and run("build", "build", "--lean-derive", "main.hl", *target, *tuning, "-o", binary):
        report = audit("linked", True)
    if report is None:
        report = audit("model", False)
    if report is None:
        raise RuntimeError(f"Missing coverage in {work} with {status}")
    row = dict(report, fixture=src.name, backend=backend, status=status)
    (work / "result.json").write_text(json.dumps(row, indent=2) + "\n")
    print(backend, src.stem, row["claims"], row["model_theorems"],
          row["linked_claims"], status, flush=True)
    return row


def summarize(results, backend):
    rows = [r for r in results if r["backend"] == backend]
    totals = {k: sum(r[k] for r in rows)
              for k in ("claims", "model_theorems", "linked_claims")}
    # Source sites, including repeated calls, survive inlining. A binding
    # at the callee alone says nothing about an optimized caller.
    sites = [(r["fixture"], s) for r in rows for s in r["call_sites"]]
    missing = [{"fixture": fixture, **site} for fixture, site in sites
               if site["enclosing_theorem"] is None]
    methods = [m for r in rows for m in r.get("receivers", [])]
    retries = [m for r in rows for m in (r.get("idempotency") or [])]
    inferred = [m for r in rows for m in (r.get("inferred_repetition") or [])]

    def counts(methods, callers=False):
        statuses = [m["status"] for m in methods
                    if (m.get("source") == "composition") == callers]
        keys = ("proved", "unresolved") if callers else ("proved", "refuted", "assumed", "unresolved")
        return {k: statuses.count(k) for k in keys}

    # Physical storage and event delivery each require their own
    # contract. Neither adds a claim or a linked proof to the totals.
    stores = [m["storage"] for m in retries + inferred if m.get("storage")]
    projected = [m for r in rows for m in (r.get("method_projections") or [])]
    views = [m for m in projected if m.get("retry")]
    direct = [m["direct_repetition"] for m in projected if m.get("direct_repetition")]
    # A template proof recognizes a fixed instruction sequence. An
    # interpreted one derives its model from the instructions.
    evidence = {k: sum(r.get("evidence", {}).get(k, 0) for r in rows)
                for k in ("template", "instruction_semantics", "unknown")}
    return dict(totals, fixtures=len(rows), call_sites=len(sites),
                open_claims=sum(len(r["open_ordinals"]) for r in rows),
                model_only_claims=sum(len(r["model_only_ordinals"]) for r in rows),
                dependency_audits=sum(r["dependency_policies_checked"] for r in rows),
                term_replay_packages=sum(r["replayed_term_roots"] is not None for r in rows),
                replayed_term_roots=sum(r["replayed_term_roots"] or 0 for r in rows),
                execution_theorems=sum(len(r["executions"] or []) for r in rows),
                skipped_executions=sum(len(r["skipped_executions"] or []) for r in rows),
                idempotency=counts(retries),
                composed_callers=counts(retries, callers=True),
                inferred_repetition=counts(inferred),
                inferred_callers=counts(inferred, callers=True),
                retry_correspondences=len(views),
                direct_caller_checks=counts(direct),
                invocation_histories=(sum(bool(m["retry"].get("invocations")) for m in views)
                                      + sum(r["status"] == "proved" for r in direct)),
                lost_acknowledgements=(sum(bool(m["retry"].get("lost_retry")) for m in views)
                                       + sum(bool(r.get("lost_retry")) for r in direct)),
                conditional_private_histories=sum(
                    m["retry"].get("history", {}).get("internal", {}).get("status") == "conditional"
                    for m in views),
                conditional_functional_histories=sum(
                    m["retry"].get("history", {}).get("status") == "conditional" for m in views),
                conditional_stores=sum(s["status"] == "conditional" for s in stores),
                conditional_histories=sum(s.get("history", {}).get("status") == "conditional"
                                          for s in stores),
                linked_proofs_by_evidence=evidence,
                receiver_methods=len(methods),
                storage_proofs=sum(bool(m["storage"]) for m in methods),
                exchange_proofs=sum(bool(m["exchange"]) for m in methods),
                enclosing_proofs=len(sites) - len(missing),
                command_proofs=sum(r.get("command") is not None for r in rows),
                whole_program_proofs=sum(r["whole_program"] for r in rows),
                unchecked_calls=missing)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--hale", default="hale")
    parser.add_argument("--jobs", type=int, default=1)
    parser.add_argument("--replay-terms", action="store_true",
                        help="export the original theorem roots and replay with leanchecker and lean4lean")
    parser.add_argument("--linked", action="store_true",
                        help="also build native and Wasm32 artifacts with a supporting compiler")
    parser.add_argument("--target-cpu", default="portable",
                        help="CPU for native builds, or `native` for this host")
    parser.add_argument("output", type=Path, help="new output directory")
    args = parser.parse_args()
    hale = shutil.which(args.hale)
    if not hale:
        parser.error("Hale compiler not found")
    if args.linked:
        help_text = subprocess.check_output([hale, "verify", "--help"], text=True)
        if "--lean-artifact" not in help_text:
            parser.error("--linked requires a compiler with --lean-artifact")
    if args.jobs < 1:
        parser.error("--jobs must be positive")
    sources = sorted(Path("tests/lean/verification").glob("*.hl"))
    if not sources:
        parser.error("Run at the Hale repository root")
    root = args.output.resolve()
    root.mkdir()
    targets = ["native", "wasm32"] if args.linked else ["model"]
    # Retain explicit target exclusions in the report. A missing profile
    # on a supported target must still count as a model-only result.
    excluded = {"model": {}, "native": {"quote.hl": "JavaScript import"},
                "wasm32": {"logging.hl": "process environment, clock and threaded adapter"}}
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        tasks = [pool.submit(measure, src, target, root, Path(hale).resolve(),
                             args.target_cpu, args.replay_terms)
                 for src in sources for target in targets
                 if src.name not in excluded[target]]
        results = [task.result() for task in tasks]
    (root / "report.json").write_text(json.dumps(results, indent=2) + "\n")
    summary = {target: dict(summarize(results, target), excluded=excluded[target])
               for target in targets}
    if args.linked:
        summary["native"]["target_cpu"] = args.target_cpu
    (root / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    for target, counts in summary.items():
        print(target, {k: v for k, v in counts.items() if k != "unchecked_calls"})
    for row in results:
        failed = any(code for key, code in row["status"].items()
                     if key.endswith(("replay", "audit")))
        if failed or not row["dependency_policies_checked"] or row["flags"] or row["holes"]:
            raise SystemExit("Review audit or extraction failures in report.json")


if __name__ == "__main__":
    main()
