"""The kernel inventory cannot lose failed roots or promote survey candidates."""
import hashlib
import importlib.util
import json
import tempfile
import unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location("coverage_tool", Path(__file__).with_name("lean-kernel-coverage.py"))
tool = importlib.util.module_from_spec(spec)
spec.loader.exec_module(tool)


testspec = importlib.util.spec_from_file_location("extraction", Path(__file__).with_name("extract-lean-kernel.py"))
extraction = importlib.util.module_from_spec(testspec)
testspec.loader.exec_module(extraction)


class Selection(unittest.TestCase):
    def test_reachable_private_roots_and_external_paths(self):
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp)
            (d / "Main.lean").touch()
            dump = d / "declarations.jsonl"
            rows = [dict(name=n, kind="theorem", module=m, type_uses=t, proof_uses=p)
                    for n, m, t, p in [
                        ("R", "Main", [], ["E"]), ("E", "External", ["_private.Main.0.T"], []),
                        ("_private.Main.0.T", "Main", [], ["R"]), ("Unused", "Main", [], [])]]
            dump.write_text("".join(json.dumps(r)+"\n" for r in rows))
            got = extraction.inventory(dump, d, "R")
            self.assertEqual(set(got), {"R", "_private.Main.0.T"})
            self.assertEqual(list(extraction.batches(got, 1)), [["R"], ["_private.Main.0.T"]])
            dump.write_text(json.dumps(rows[0]))
            with self.assertRaises(ValueError):
                extraction.inventory(dump, d, "R")


def expression(n):
    row = dict(name=n, module="M", kind="theorem", syntax_nodes=1, occurrences=[0])
    if n == "a":
        row["kernel_error"] = "scope"
    return json.dumps(row)


class Accounting(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.folder = Path(self.temp.name)
        self.chunk = self.folder / "chunk-0.jsonl"
        self.survey = self.folder / "counts.jsonl"
        self.inventory = {n: ["theorem", "M"] for n in "abcdefgh"}
        self.rows = {}
        expr = []
        for n in self.inventory:
            line = expression(n)
            expr.append(line)
            self.rows[n] = dict(name=n, module="M", kind="theorem",
                                representation="typed", structural_roundtrip=True, syntax_nodes=1, occurrences=1,
                                expression_sha256=hashlib.sha256(line.encode()).hexdigest(),
                                correspondence="unchecked")
        self.rows["a"].update(representation="syntax", failure_stage="annotation", reason="scope")
        self.rows["b"].update(failure_stage="projection", reason="term")
        for n, k in zip("cdef", ("unsupported", "exhausted", "unresolved", "counterexample")):
            self.rows[n].update(projected=True,
                                independent_proof=dict(verdict="uncertified", diagnostic=dict(kind=k)))
        for n in "gh":
            self.rows[n].update(projected=True, candidate=True)
        self.chunk.write_text("\n".join(expr)+"\n")
        self.survey.write_text("".join(json.dumps(r)+"\n" for r in self.rows.values()))

    def test_combined_denominator(self):
        rows = tool.read_survey(self.inventory, [(self.chunk, self.survey)])
        batch = self.folder
        names = list("gh")
        declarations = []
        with (batch / "expressions.jsonl").open("w") as f:
            for n in reversed(names):
                print(expression(n), file=f)
                record = dict(name=n, status="typed", kind="theorem", module="M",
                              correspondence=dict(name=n, candidate=n, corresponds=(n == "g")))
                if n == "g":
                    record["independent_proof"] = dict(verdict="holds", theorem=n)
                else:
                    record["failure_stage"] = "correspondence"
                declarations.append(record)
        (batch / "coverage.json").write_text(json.dumps(dict(
            index_proofs=dict(status="complete"), structural_roundtrip=True, declarations=declarations)))
        tool.checked_batch(rows, names, batch)
        result = tool.summarize(rows)
        self.assertEqual(result["theorems"], 8)
        self.assertEqual(result["proved"], ["g"])
        self.assertEqual(result["statement_correspondence"], {"matched":1, "mismatch":1, "unchecked":6})
        self.assertEqual(len(result["proof_recovery"]), 8)
        self.assertEqual(len(result["ranked_first_refusals"]), 7)
        rows["h"]["expression_sha256"] = "00"
        with self.assertRaises(ValueError):
            tool.checked_batch(rows, names, batch)

    def test_survey_binding(self):
        binding = dict(binary_sha256="current", survey_sha256=tool.file_digest(self.survey))
        self.survey.with_suffix(".stats").write_text(json.dumps(binding))
        tool.survey_input([], "current", self.chunk, self.survey, True)
        with self.assertRaises(ValueError):
            tool.survey_input([], "different", self.chunk, self.survey, True)
        self.survey.write_text("changed")
        with self.assertRaises(ValueError):
            tool.survey_input([], "current", self.chunk, self.survey, True)

    def test_incomplete_duplicate_or_forged(self):
        pair = (self.chunk, self.survey)
        with self.assertRaises(ValueError):
            tool.read_survey(self.inventory, [pair, pair])
        with self.assertRaises(ValueError):
            tool.read_survey({**self.inventory, "z":["theorem","M"]}, [pair])
        fresh = self.survey.read_text()
        for bad in (fresh.splitlines()[0], fresh.replace('"unchecked"', '"matched"'),
                    fresh.replace('"uncertified"', '"holds"'),
                    fresh.replace('"name": "a"', '"name": "b"', 1),
                    fresh.replace('"reason": "term"', '"candidate": true'),
                    fresh.replace('"reason": "term"', '"reason": ""')):
            self.survey.write_text(bad)
            with self.assertRaises(ValueError):
                tool.read_survey(self.inventory, [pair])


if __name__ == "__main__":
    unittest.main()
