#!/usr/bin/env python3
"""Check compiler-generated structural plans in a trusted, built Lake project.

Compile only the local verifier. The plan and the proof bundle are data.
Use a new output directory for each run. With --require-all, any refusal
causes a nonzero exit, including an empty or truncated proof inventory.
"""
import argparse
from collections import Counter
import hashlib
from itertools import zip_longest
import json
from pathlib import Path
import subprocess
import tempfile


def require(ok, message):
    if not ok:
        raise ValueError(message)


def unique(items):
    result = dict(items)
    require(len(result) == len(items), "duplicate JSON key")
    return result


def parse(line):
    return json.loads(line, object_pairs_hook=unique)


def verify(module, plans, dest):
    src = Path(__file__).resolve().parents[1] / "lean/Verification/StructuralReplay.lean"
    with tempfile.TemporaryDirectory() as scratch:
        tmp = Path(scratch)
        c = tmp / "Replay.c"
        exe = tmp / "Replay"
        subprocess.run(["lean", "-j1", "-DwarningAsError=true", "-R", src.parent, "-c", c, src],
                       check=True)
        subprocess.run(["leanc", "-O3", "-o", exe, c], check=True)
        subprocess.run(["lake", "env", exe, module, plans, dest], check=True)


def account(plans, out, inventory, require_all):
    names = {}
    status = Counter()
    methods = Counter()
    heads = Counter()
    equality = 0
    evidence = hashlib.sha256()
    proof_names = {}
    with (plans.open("rb") as inputs, (out / "results.jsonl").open("rb") as results,
          (out / "proofs.jsonl").open("wb") as proofs):
        for line, checked in zip_longest(inputs, results):
            require(line and checked, "unequal input and checked row counts")
            row, answer = parse(line), parse(checked)
            n = row["name"]
            require(n not in names and n == answer["name"], f"unexpected or duplicate theorem {n}")
            names[n] = ["theorem", row["module"]]
            require(row["expression_sha256"] == answer["expression_sha256"]
                    and answer["correspondence"] is True, f"statement mismatch for {n}")
            plan = row.get("plan", {})
            equality += int(plan.get("equality", False))
            recovery = answer["recovery"]
            label = recovery["status"]
            status[label] += 1
            if label == "holds":
                step = recovery["proof"]
                require(isinstance(step, dict) and step in plan.get("attempts", []),
                        f"unplanned proof for {n}")
                methods[step["op"]] += 1
                proof_names[n] = names[n]
                # Replay only the successful instruction, with the full typed statement.
                plan["attempts"] = [step]
                data = (json.dumps(row, sort_keys=True, separators=(",", ":"),
                                   ensure_ascii=False) + "\n").encode()
                proofs.write(data)
                evidence.update(data)
            else:
                require(recovery["proof"] is None, f"unexpected proof for {n}")
                heads[label, plan.get("head", "unavailable")] += 1
    require(names, "no statements")
    if inventory is not None:
        selected = {n: r for n, r in parse(inventory.read_bytes()).items() if r[0] == "theorem"}
        require(names == selected, "theorem inventory mismatch")
    if require_all:
        require(inventory is not None and names == proof_names, "incomplete proof replay")
    (out / "proofs.json").write_text(json.dumps(proof_names, ensure_ascii=False, sort_keys=True) + "\n")
    return dict(theorems=len(names), statement_correspondence=len(names), equality=equality,
                per_attempt=dict(kernel_heartbeats=200000, kernel_recursion=2048),
                proof_recovery=status, methods=methods, proved=sorted(proof_names),
                proofs_sha256=evidence.hexdigest(),
                blockers=[dict(status=k[0], head=k[1], roots=v)
                          for k, v in sorted(heads.items(), key=lambda x: (-x[1], x[0]))])


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--module", required=True)
    p.add_argument("--plans", type=Path, required=True)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--inventory", type=Path, help="exact expected theorem names, kinds and modules")
    p.add_argument("--require-all", action="store_true",
                   help="check each winning instruction against its saved theorem inventory")
    args = p.parse_args()
    args.out.mkdir()
    verify(args.module, args.plans.resolve(), (args.out / "results.jsonl").resolve())
    report = account(args.plans, args.out, args.inventory, args.require_all)
    (args.out / "coverage.json").write_text(
        json.dumps(report, indent=2, ensure_ascii=False, sort_keys=True) + "\n")
    print(json.dumps({k: report[k] for k in ("theorems", "statement_correspondence",
                                             "equality", "proof_recovery", "methods")}, sort_keys=True))


if __name__ == "__main__":
    main()
