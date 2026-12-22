"""Run with python3 scripts/test_lean_cone_coverage.py after installing ijson."""

from itertools import permutations
from pathlib import Path
import runpy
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
                    measure["cuts"](graph, 0)
                continue
            cuts = measure["cuts"](graph, 0)
            for n in graph:
                self.assertEqual(cuts[n], 3 - len(reachable(graph, n)), graph)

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
