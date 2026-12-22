"""Run with python3 scripts/test_lean_cone_coverage.py after installing ijson."""

from itertools import permutations
import json
from pathlib import Path
import runpy
from tempfile import TemporaryDirectory
import unittest

measure = runpy.run_path(str(Path(__file__).with_name("lean-cone-coverage.py")))


def reachable(graph, without=None):
    todo = [0]
    seen = set()
    while todo:
        n = todo.pop()
        if n != without and n not in seen:
            seen.add(n)
            todo.extend(graph[n])
    return seen


class Measurements(unittest.TestCase):
    def test_cuts_against_node_removal(self):
        # All simple directed graphs on four vertices include cycles,
        # diamonds and shared subgraphs with independent paths from the root.
        edges = list(permutations(range(4), 2))
        for mask in range(1 << len(edges)):
            graph = {i: [] for i in range(4)}
            for bit, (a, b) in enumerate(edges):
                if mask & (1 << bit):
                    graph[a].append(b)
            if len(reachable(graph)) != 4:
                with self.assertRaises(ValueError):
                    measure["cuts"](graph, 0, graph)
                continue
            cuts = measure["cuts"](graph, 0, graph)
            for n in graph:
                self.assertEqual(cuts[n], 3 - len(reachable(graph, n)), graph)

    def test_paths_through_external_modules(self):
        # Removing A loses C. It also loses Y outside the project, but
        # B is still reachable via the external X and must not be counted.
        graph = {"Root": ["A", "X"], "A": ["B", "C", "Y"], "X": ["B"],
                 "B": [], "C": [], "Y": []}
        with TemporaryDirectory() as tmp:
            path = Path(tmp)
            (path / "Project.lean").touch()
            (path / "main.hl").touch()
            rows = []
            with (path / "declarations.jsonl").open("w") as f:
                for n, edges in graph.items():
                    module = "External" if n in ("X", "Y") else "Project"
                    row = dict(name=n, module=module, kind="theorem", hypotheses=[],
                               type_uses=edges if n == "X" else [],
                               proof_uses=[] if n == "X" else edges)
                    print(json.dumps(row), file=f)
                    rows.append(dict(name=n, symbol=n, locus="L", layer=0))
            locus = dict(symbol="L", layer=0, declarations=list(graph), callees=[],
                         domains=["Project", "External"], kind="theory")
            report = dict(schema=1, mode="supplied-jsonl", root="Root", fold_imports=False,
                          reachable_symbols=6, projected_nodes=6, type_edges=1, proof_edges=5,
                          holes=[], flagged=[], closed_over_dump=True, loci=[locus],
                          declarations=rows, hale_sha256=measure["sha"](path / "main.hl"),
                          dump_sha256=measure["sha"](path / "declarations.jsonl"))
            (path / "coverage.json").write_text(json.dumps(report))
            audit, roots, _ = measure["inspect_cone"](path, path)
            self.assertEqual(set(roots), {"Root", "A", "B", "C"})
            self.assertEqual(audit["narrow_waists"], [
                dict(theorem="A", other_project_rows_cut_off=1)
            ])

    def test_evidence(self):
        row = dict(kind="theorem")
        self.assertEqual(measure["evidence"](row)["hypotheses_missing"], 1)
        link = dict(consumer="c", index=2, provider="p")
        row.update(hypotheses=[], bindings=[link, link])
        counts = measure["evidence"](row)
        self.assertEqual(counts["hypotheses_missing"], 0)
        self.assertEqual(counts["bindings"], 1)

    def test_outcomes(self):
        outcome = measure["outcome"]
        self.assertEqual(outcome(dict(verdict="violated")), "counterexample")
        self.assertEqual(outcome(dict(verdict="holds")), "holds")
        self.assertEqual(outcome(dict(verdict="uncertified")), "uncertified")
        for kind in ("exhausted", "unresolved", "unsupported"):
            self.assertEqual(outcome(dict(verdict="uncertified", diagnostic=dict(kind=kind))), kind)

    def test_batches(self):
        roots = ["_private.C.0.n", *(f"C.n{i}" for i in range(4097))]
        batches = list(measure["batches"](roots[::-1]))
        self.assertEqual([len(batch) for _, batch in batches], [4096, 1, 1])
        self.assertEqual(sorted(n for _, batch in batches for n in batch), sorted(roots))


if __name__ == "__main__":
    unittest.main()
