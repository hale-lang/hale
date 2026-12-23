#!/usr/bin/env python3
"""Prepare bounded batches for lean-kernel-coverage.py in a trusted Lake project."""
import argparse
import json
import subprocess
from pathlib import Path


def require(ok, message):
    if not ok:
        raise ValueError(message)


def parse(line):
    def unique(items):
        obj = dict(items)
        require(len(obj) == len(items), "duplicate JSON key in declaration")
        return obj
    return json.loads(line, object_pairs_hook=unique)


def inventory(dump, source, root):
    modules = {".".join(p.relative_to(source).with_suffix("").parts)
               for p in source.rglob("*.lean")}
    require(modules, "no project source modules")
    # Follow every edge, including those passing through imported modules.
    # Record offsets instead of keeping the dump's expanded expressions.
    offsets = {}
    with dump.open("rb") as f:
        while True:
            pos = f.tell()
            line = f.readline()
            if not line:
                break
            r = parse(line)
            name = r["name"]
            require(name not in offsets, "duplicate declaration " + name)
            offsets[name] = pos
        work = [root]
        seen = {root}
        selected = {}
        while work:
            name = work.pop()
            require(name in offsets, "unresolved declaration " + name)
            f.seek(offsets[name])
            r = parse(f.readline())
            require(r["name"] == name, "changed declaration dump")
            if r["module"] in modules:
                selected[name] = (r["kind"], r["module"])
            for dep in r["type_uses"] + r["proof_uses"]:
                if dep not in seen:
                    work.append(dep)
                    seen.add(dep)
    require(selected, "no project declarations in the selected cone")
    return selected


def batches(names, limit):
    # Keep argv below a conservative byte count, including long private names.
    current, size = [], 0
    for name in sorted(names):
        extra = len(name.encode()) + 9
        require(extra <= 120000, "root exceeds the command argument limit")
        if len(current) == limit or size + extra > 700000:
            yield current
            current, size = [], 0
        current.append(name)
        size += extra
    if current:
        yield current


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--module", required=True)
    p.add_argument("--root", required=True)
    p.add_argument("--dump", type=Path, required=True)
    p.add_argument("--source", type=Path, required=True, help="Lean module source root")
    p.add_argument("--out", required=True, type=Path)
    p.add_argument("--batch-size", type=int, default=8192)
    args = p.parse_args()
    require(args.batch_size > 0, "invalid extraction batch size")
    targets = inventory(args.dump, args.source, args.root)
    out = args.out.resolve()
    out.mkdir()
    (out / "inventory.json").write_text(json.dumps(targets, ensure_ascii=False, sort_keys=True),
                                         encoding="utf-8")
    src = Path(__file__).resolve().parents[1] / "lean/Verification/Expressions.lean"
    c = out / "Expressions.c"
    exe = out / "Expressions"
    subprocess.run(["lean", "-j1", "-R", src.parent, "-c", c, src], check=True)
    subprocess.run(["leanc", "-O3", "-o", exe, c], check=True)
    for i, batch in enumerate(batches(targets, args.batch_size)):
        path = out / f"chunk-{i:04d}.jsonl"
        temp = path.with_suffix(".part")
        subprocess.run(["lake", "env", exe, "--kernel", args.module, temp, *batch], check=True)
        expected = set(batch)
        with temp.open("rb") as f:
            for line in f:
                row = parse(line)
                n = row["name"]
                require(n in expected and targets[n] == (row["kind"], row["module"]),
                        "incorrect extracted declaration " + n)
                expected.remove(n)
        require(not expected, "incomplete extraction")
        temp.rename(path)
        print(path.name, len(batch), flush=True)


if __name__ == "__main__":
    main()
