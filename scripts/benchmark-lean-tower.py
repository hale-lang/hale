#!/usr/bin/env python3
"""Measure full canonical Hale tower verification and both replays on Linux.

Run scripts/benchmark-lean-tower.py HALE APP ROOT NEW_DIR with Python 3.10+.
APP must include the complete declarations.jsonl and the unfolded main.hl.
"""
import json
import os
from pathlib import Path
import resource
import subprocess
import sys
import time


def ceiling():
    soft, hard = resource.getrlimit(resource.RLIMIT_AS)
    return min([10 * 1024**3] + [n for n in (soft, hard) if n != resource.RLIM_INFINITY])


def limit():
    cap = ceiling()
    resource.setrlimit(resource.RLIMIT_AS, (cap, cap))
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))


def tree(pid):
    todo, seen = {str(pid)}, set()
    total = 0
    while todo:
        item = todo.pop()
        if item in seen:
            continue
        seen.add(item)
        folder = Path("/proc") / item
        try:
            pages = int((folder / "statm").read_text().split()[1])
            total += pages * os.sysconf("SC_PAGE_SIZE") // 1024
            for task in (folder / "task").iterdir():
                todo.update((task / "children").read_text().split())
        except (OSError, IndexError, ValueError):
            pass  # A process can exit between the two observations.
    return total


def measure(cmd, metrics):
    started = time.monotonic()
    proc = subprocess.Popen(cmd, preexec_fn=limit)
    peak = 0
    while proc.poll() is None:
        peak = max(peak, tree(proc.pid))
        try:
            proc.wait(timeout=0.05)
        except subprocess.TimeoutExpired:
            pass
    r = resource.getrusage(resource.RUSAGE_CHILDREN)
    stats = dict(exit=proc.returncode, elapsed_s=round(time.monotonic() - started, 3),
                 user_s=r.ru_utime, sys_s=r.ru_stime, max_rss_kib=r.ru_maxrss,
                 tree_sample_kib=peak, max_address_space_bytes=ceiling(), argv=cmd)
    metrics.write_text(json.dumps(stats, indent=2) + "\n")
    print(json.dumps(stats), flush=True)
    if proc.returncode or peak * 1024 > ceiling():
        raise SystemExit("verification failed or process tree exceeded budget")


def main():
    # One fresh parent per run separates the process high-water marks.
    if len(sys.argv) >= 4 and sys.argv[1] == "--measure":
        measure(sys.argv[3:], Path(sys.argv[2]))
        return
    if len(sys.argv) != 5 or sys.platform != "linux":
        raise SystemExit(__doc__)
    hale, app, root, out = sys.argv[1:]
    dest = Path(out).resolve()
    dest.mkdir()
    package = dest / "package"
    env = dict(os.environ, TMPDIR=str(dest))
    for label, cmd in [
        ("full", [hale, "ingest-lean", "--verify-architecture", app, root, "-o", package]),
        ("python", [sys.executable, Path(__file__).with_name("check-lean-tower.py"), app, root, package]),
        ("replay", [hale, "ingest-lean", "--check-architecture", package, app, root]),
    ]:
        with (dest / (label + ".log")).open("w") as log:
            subprocess.run([sys.executable, __file__, "--measure", dest / (label + ".json"), *cmd],
                           stdout=log, stderr=subprocess.STDOUT, check=True, env=env)
        print(label, (dest / (label + ".json")).read_text(), flush=True)


if __name__ == "__main__":
    main()
