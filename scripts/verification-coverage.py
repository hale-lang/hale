"""Build and audit the verification fixtures natively and on Wasm32.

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


def measure(src, backend, root, hale, cpu):
    work = root / backend / src.stem
    work.mkdir(parents=True)
    shutil.copyfile(src, work / "main.hl")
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
            return None
        report = json.loads((work / graph / "coverage.json").read_text())
        run(graph + "-replay", "verify", graph + "/main.hl", "--lean", "replay",
            "--lean-derive", "--check-lean", "replay")
        return dict(report["package"], declarations=report["reachable_symbols"],
                    flags=report["flagged"], holes=report["holes"])

    report = None
    tuning = [] if target or cpu == "native" else ["--target-cpu", cpu]
    if run("build", "build", "main.hl", *target, *tuning, "-o", binary):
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
    # A template proof recognizes a fixed instruction sequence. An
    # interpreted one derives its model from the instructions.
    evidence = {k: sum(r.get("evidence", {}).get(k, 0) for r in rows)
                for k in ("template", "instruction_semantics", "unknown")}
    return dict(totals, fixtures=len(rows), call_sites=len(sites),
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
    parser.add_argument("--target-cpu", default="portable",
                        help="CPU for native builds, or `native` for this host")
    parser.add_argument("output", type=Path, help="new output directory")
    args = parser.parse_args()
    hale = shutil.which(args.hale)
    if not hale:
        parser.error("Hale compiler not found")
    if args.jobs < 1:
        parser.error("--jobs must be positive")
    sources = sorted(Path("tests/lean/verification").glob("*.hl"))
    if not sources:
        parser.error("Run at the Hale repository root")
    root = args.output.resolve()
    root.mkdir()
    targets = ["native", "wasm32"]
    # Retain explicit target exclusions in the report. A missing profile
    # on a supported target must still count as a model-only result.
    excluded = {"native": {"quote.hl": "JavaScript import"},
                "wasm32": {"logging.hl": "process environment, clock and threaded adapter"}}
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        tasks = [pool.submit(measure, src, target, root, Path(hale).resolve(),
                             args.target_cpu)
                 for src in sources for target in targets
                 if src.name not in excluded[target]]
        results = [task.result() for task in tasks]
    (root / "report.json").write_text(json.dumps(results, indent=2) + "\n")
    summary = {target: dict(summarize(results, target), excluded=excluded[target])
               for target in targets}
    summary["native"]["target_cpu"] = args.target_cpu
    (root / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    for target, counts in summary.items():
        print(target, {k: v for k, v in counts.items() if k != "unchecked_calls"})
    for row in results:
        failed = any(code for key, code in row["status"].items()
                     if key.endswith(("replay", "audit")))
        if failed or row["flags"] or row["holes"]:
            raise SystemExit("Review audit or extraction failures in report.json")


if __name__ == "__main__":
    main()
