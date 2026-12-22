"""Measure translation of explicit Int64 declarations in the project's Lean sources.

Run from a trusted Lake project, e.g. in lean/HaleCore:
python3 ../../scripts/lean-translation-coverage.py --hale ../../target/release/hale

The denominator excludes macro-generated names and implicit dependencies. Only
Lean's compiled Init module supplies expressions. Source selects names only.
"""
import argparse
from collections import Counter
import json
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory


HEADER = re.compile(
    r"^\s*(?:@\[[^\]]*\]\s*)*(?:public\s+)?(?:protected\s+)?"
    r"(def|theorem)\s+(Int64\.[\w'.]+)(?=\s|:|$)"
)


def discover():
    prefix = subprocess.check_output(["lean", "--print-prefix"], text=True).strip()
    source = Path(prefix) / "src/lean/Init/Data/SInt"
    roots = {}
    for path in sorted(source.glob("*.lean")):
        depth = 0
        for line in path.read_text(encoding="utf-8").splitlines():
            # Skip line comments and nested block comments in these sources.
            code = ""
            for part in re.split(r"(/-|-/|--)", line):
                if part == "/-":
                    depth += 1
                elif part == "-/" and depth:
                    depth -= 1
                elif not depth:
                    if part == "--":
                        break
                    code += part
            match = HEADER.match(code)
            if match:
                kind, name = match.groups()
                if name in roots:
                    raise ValueError(f"Duplicate declaration {name} in {path}")
                roots[name] = kind
        if depth:
            raise ValueError(f"Unterminated comment in {path}")
    if set(roots.values()) != {"def", "theorem"}:
        raise ValueError(f"Expected Int64 definitions and theorems in {source}")
    return roots


def summarize(roots, declarations):
    seen = set()
    counts = Counter()
    reasons = Counter()
    for row in declarations:
        if row["root"] is False:
            continue
        name, kind, status = row["name"], row["kind"], row["status"]
        if row["root"] is not True or name in seen or roots.get(name) != kind:
            raise ValueError(f"Unexpected or duplicate root {name} ({kind})")
        if status not in ("translated", "unsupported"):
            raise ValueError(f"Unknown status {status} for {name}")
        seen.add(name)
        counts[kind, status] += 1
        if status == "unsupported":
            reason = row.get("reason")
            if not reason or row.get("symbol") is not None:
                raise ValueError(f"Unsupported root with missing reason or emitted symbol: {name}")
            reasons[reason.split(" at node ", 1)[0]] += 1
        elif not row.get("symbol"):
            raise ValueError(f"Missing translated symbol for {name}")
    if seen != roots.keys():
        raise ValueError(f"Missing roots: {sorted(roots.keys() - seen)}")
    for kind, total in sorted(Counter(roots.values()).items()):
        print(f"{kind}  {counts[kind, 'translated']}/{total} translated, "
              f"{counts[kind, 'unsupported']} unsupported")
    for reason, n in reasons.most_common(10):
        print(f"{n:5}  {reason}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--hale", default="hale")
    args = parser.parse_args()
    subprocess.run(["lean", "--version"], check=True)
    roots = discover()
    with TemporaryDirectory() as tmp:
        out = Path(tmp) / "translation"
        cmd = [args.hale, "ingest-lean", "--translate", "--module", "Init",
               *sorted(roots), "-o", out]
        result = subprocess.run(cmd)
        if result.returncode:
            raise SystemExit(f"ingest-lean failed with exit code {result.returncode}")
        report = json.loads((out / "coverage.json").read_text(encoding="utf-8"))
        summarize(roots, report["declarations"])


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, TypeError, subprocess.CalledProcessError) as error:
        raise SystemExit(f"Cannot measure Lean translation coverage: {error}") from error
