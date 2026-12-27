"""Distribute lean_verify tests from one nextest archive across the Linux jobs."""

import json
import re
import subprocess
import sys
from pathlib import Path


SUITE = "binary(lean_verify)"


def timings():
    costs = {}
    for line in Path(__file__).with_name("lean-replay-ms.txt").read_text().splitlines():
        if line and not line.startswith("#"):
            ms, name = line.split()
            costs[name] = int(ms)
    return costs


def partition(names, costs, count):
    # Historical data orders work only. The archive decides membership.
    parts = [[] for _ in range(count)]
    loads = [0] * count
    for name in sorted(names & costs.keys(), key=lambda t: (-costs[t], t)):
        i = loads.index(min(loads))
        parts[i].append(name)
        loads[i] += costs[name]
    for i, name in enumerate(sorted(names - costs.keys())):
        parts[i % count].append(name)
    return parts


def selection(catalog, part, count):
    if not 1 <= part <= count:
        raise ValueError("invalid Lean partition")
    cases = [(name, case) for suite in catalog["rust-suites"].values()
             for name, case in suite["testcases"].items()]
    names = {name for name, case in cases if case["filter-match"]["status"] == "matches"}
    # Fall back for an unexpected inventory or names requiring filter escaping.
    # Never interpolate arbitrary text into nextest's filter language.
    fallback = ["-E", SUITE, "--partition", f"count:{part}/{count}"]
    if len(cases) != catalog["test-count"] or any(
        not re.fullmatch(r"[A-Za-z0-9_:]+", name) for name in names
    ):
        return fallback
    parts = partition(names, timings(), count)
    if not all(parts):
        return fallback
    tests = " | ".join(f"test(={name})" for name in parts[part - 1])
    return ["-E", f"{SUITE} & ({tests})"]


if __name__ == "__main__":
    part, count = map(int, sys.argv[1:3])
    archive = sys.argv[3:]
    listing = subprocess.check_output(
        ["cargo", "nextest", "list", *archive, "-E", SUITE, "--message-format", "json"]
    )
    args = selection(json.loads(listing), part, count)
    sys.exit(subprocess.call(
        ["cargo", "nextest", "run", *archive, *args, "--no-capture", "--no-fail-fast"]
    ))
