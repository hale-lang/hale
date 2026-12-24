#!/usr/bin/env python3
"""Run python3 scripts/check-lean-architecture.py /path/to/hale from the repo root."""
from collections import Counter
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

# Import the actual models, using their Lean decoders. No second varint decoder.
DUMP = """import Lower
import Data
open HaleCore

def dump (l : Lower) (m : Model) : IO Unit := do
  for c in l.callSites do IO.println s!"call F{c.owner} F{c.callee}"
  for (f, t) in l.memberOf do IO.println s!"member F{f} L{t}"
  for t in m.sealed do IO.println s!"seal L{t}"
  for r in m.directEffects do IO.println s!"label F{r.fn} {r.atoms}"
  for e in m.edges do IO.println s!"edge {repr e.kind} F{e.src} F{e.dst} {repr e.topic}"
  for g in m.groups do
    IO.println s!"group G{g.group}"
    for f in g.fns do IO.println s!"fn G{g.group} F{f}"
    for t in g.loci do IO.println s!"locus G{g.group} L{t}"

def main : IO Unit := do
  dump lower full
  IO.println "---"
  dump data.lower data.model
"""


def renames(ordinary, coverage):
    # The ordinary emitter annotates numeric IDs with their resolved names.
    names = {}
    layers = {l["symbol"]: l["layer"] for l in coverage["loci"]}
    entry = 3 * coverage["projected_nodes"]
    for kind, num, name in re.findall(r"L_(fn|locus|group)_(\d+) \(([^()]+)\)", ordinary):
        if kind == "fn":
            if name in ("main", "headline_entry"):
                index, layer = entry + (name == "main"), max(layers.values()) + 1
            else:
                owner, method = name.split("::")
                role, n = method.split("_")
                index = 3 * int(n) + ("decl", "statement", "proof").index(role)
                layer = layers[owner]
            names["F" + num] = f"F{(2 * index + 1) << layer}"
        elif kind == "locus" and name in layers:
            names["L" + num] = "L" + name.split("_")[1]
        elif kind == "group":
            if name.startswith("layer_"):
                index = 3 + 2 * int(name.split("_")[1])
            elif name.startswith("upper_from_"):
                index = 2 + 2 * int(name.split("_")[2])
            else:
                index = ("headline", "horizon_loci", "theory_loci").index(name)
            names["G" + num] = f"G{index}"
    return names


def require(condition, problem):
    if not condition:
        raise ValueError(problem)


def compare(work):
    std, packed = work / "standard", work / "packed"
    report = json.loads((std / "MANIFEST.json").read_text())
    compact = json.loads((packed / "MANIFEST.json").read_text())
    derivation = report["derivation"]
    require(not report["not_emitted"] and not derivation["mismatches"] and not derivation["runs_skipped"],
            "incomplete ordinary verification")
    require(derivation["theorem"] == compact["derivation"] == "derivation_checked",
            "derivation mismatch")
    require(report["atoms"] == ["alloc", "lean_custom_axiom", "lean_hole", "lean_native_decide",
                                "lean_sorry", "lean_unsafe"], "effect atom mismatch")
    claims = {t["ordinal"]: t["name"] for t in report["theorems"]}
    require(list(claims.values()) == compact["claims"], "claim mismatch")
    require([claims[t["ordinal"]] + "_runs" for t in derivation["runs"]] == compact["execution_theorems"],
            "execution theorem mismatch")
    names = renames((std / "Lower.lean").read_text() + (std / "Model.lean").read_text(),
                    json.loads((work / "app/coverage.json").read_text()))
    lib = std / ".lake/build/lib/lean"
    env = dict(os.environ, LEAN_PATH=os.pathsep.join(map(str, [work, lib])))
    for mod in ("Tower", "TowerData", "Data"):
        subprocess.run(["lean", "-o", work / f"{mod}.olean", f"{mod}.lean"],
                       cwd=packed, env=env, check=True)
    (work / "DumpModels.lean").write_text(DUMP)
    text = subprocess.check_output(["lean", "--run", "DumpModels.lean"], cwd=work, env=env, text=True)
    left, right = text.split("---\n")
    expected = Counter(re.sub(r"\b[FGL]\d+\b", lambda m: names[m[0]], left).splitlines())
    actual = Counter(right.splitlines())
    if expected != actual:
        raise ValueError(f"missing {expected - actual}, extra {actual - expected}")
    print(work.name, "matched", sum(actual.values()), "rows", flush=True)


def run(hale, work, fixture):
    work.mkdir()
    def command(*args):
        subprocess.run(args, cwd=work, check=True)
    shutil.copy("lean/HaleCore/lean-toolchain", work)
    if fixture is None:
        shutil.copy("tests/lean/verification/mathematics.lean", work / "Example.lean")
        (work / "lakefile.toml").write_text('name = "architecture"\n[[lean_lib]]\nname = "Example"\n')
        command("lake", "build", "Example")
        root = "Example.headline"
        command(hale, "ingest-lean", "--module", "Example", root, "-o", "app")
    else:
        root = "R"
        with (work / "graph.jsonl").open("w") as f:
            for name, module, kind, ty, proof in fixture:
                row = dict(name=name, module=module, kind=kind, type_uses=ty,
                           proof_uses=proof, signature="P", body_present=True,
                           sorry=False, unsafe=False, native_decide=False)
                print(json.dumps(row), file=f)
        command(hale, "ingest-lean", "graph.jsonl", root, "-o", "app")
    command(hale, "verify", "app/main.hl", "--lean", "standard", "--lean-derive", "--check-lean", "standard")
    command(hale, "ingest-lean", "--verify-architecture", "app", root, "-o", "packed")
    compare(work)


if __name__ == "__main__":
    cli = Path(sys.argv[1]).resolve()
    for key in ("ELAN_TOOLCHAIN", "LEAN_PATH", "LEAN_SYSROOT", "LEAN_SRC_PATH"):
        os.environ.pop(key, None)
    os.environ["LEAN_NUM_THREADS"] = "1"
    with tempfile.TemporaryDirectory() as tmp:
        run(cli, Path(tmp) / "headline", None)
        # Same graphs as tests/lean_verify/ingest.rs. The SCC uses both edge kinds.
        run(cli, Path(tmp) / "diamond", [
            ("R", "Root", "theorem", ["A"], ["B"]), ("A", "First", "theorem", [], ["C"]),
            ("B", "Second", "theorem", [], ["C"]), ("C", "Base", "theorem", [], [])])
        run(cli, Path(tmp) / "mutual", [
            ("R", "Root", "theorem", [], ["B"]), ("A", "One", "def", ["B"], ["B"]),
            ("B", "Two", "theorem", [], ["A"])])
