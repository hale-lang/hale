"""Coverage and scheduling checks for the Linux Lean matrix."""

import unittest

from lean_partition import SUITE, partition, selection, timings


def catalog(names):
    cases = {n: {"filter-match": {"status": "matches"}} for n in names}
    cases["ignored"] = {"filter-match": {"status": "mismatch", "reason": "ignored"}}
    return {
        "test-count": len(cases),
        "rust-suites": {"hale-cli::lean_verify": {"testcases": cases}},
    }


class LeanPartitions(unittest.TestCase):
    def test_replay_costs_schedule_only_present_tests(self):
        costs = {"a": 9, "b": 6, "c": 5, "d": 2, "removed": 20}
        self.assertEqual(partition(set("abcdxy"), costs, 2),
                         [["a", "d", "x"], ["b", "c", "y"]])

    def test_each_runnable_name_once_even_after_renames(self):
        names = sorted(timings())[1:] + ["new", "new::example", "renamed"]
        expected = catalog(names)
        found = []
        for i in range(1, 7):
            args = selection(expected, i, 6)
            self.assertEqual(args, selection(catalog(reversed(names)), i, 6))
            self.assertEqual(args[0], "-E")
            prefix = SUITE + " & ("
            self.assertTrue(args[1].startswith(prefix))
            found.extend(args[1][len(prefix):-1].split(" | "))
        self.assertCountEqual(found, [f"test(={name})" for name in names])

    def test_unusual_names_or_incomplete_list_use_original_partition(self):
        fallback = ["-E", SUITE, "--partition", "count:2/2"]
        names = ["first", "second", "third"]
        self.assertEqual(selection(catalog(names + ["name(with)"]), 2, 2), fallback)
        broken = catalog(names)
        broken["test-count"] += 1
        self.assertEqual(selection(broken, 2, 2), fallback)
        with self.assertRaises(ValueError):
            selection(catalog(names), 0, 2)


if __name__ == "__main__":
    unittest.main()
