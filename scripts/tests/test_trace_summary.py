import json
import runpy
import tempfile
import unittest
from pathlib import Path

summarize = runpy.run_path(str(Path(__file__).resolve().parents[1] / "trace-summary.py"))[
    "summarize"
]


class TraceSummary(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)

    def write(self, name, *rows):
        path = self.root / name
        path.write_text("".join(json.dumps(row) + "\n" for row in rows))
        return path

    @staticmethod
    def pixels(n, milliseconds):
        return {
            "action": n,
            "kind": "open" if n % 2 else "close",
            "sender": 1,
            "visible_us": [9_999_000, milliseconds * 1000],
            "slowest_peer_us": milliseconds * 1000,
        }

    def test_merge_individual_observations_and_exclude_the_sender(self):
        a = self.write("a", self.pixels(1, 2), self.pixels(2, 4))
        b = self.write("b", self.pixels(1, 1_000), self.pixels(2, 9))
        result = summarize([a, b], 2, 4)
        self.assertEqual(result["p50_us"], 4_000)
        self.assertEqual(result["p95_us"], 1_000_000)
        self.assertEqual(result["one_second_misses"], 1)
        self.assertEqual(result["edits_by_sender"], [4, 0])

    def test_truncated_display_and_timed_out_edit_are_failures(self):
        first = self.pixels(1, 2)
        for rows in ([first], [first, {"timeout_us": 5_000_000}], [first, first]):
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                summarize([self.write("trace", *rows)], 2, len(rows))

    def test_model_requires_unique_ops_and_a_commit_before_application(self):
        a = {
            "seq": 1,
            "sender": 0,
            "op": "A",
            "apply_us": [5, 6],
            "commit_us": 3,
            "slowest_peer_us": 6,
        }
        b = {
            "seq": 2,
            "sender": 1,
            "op": "B",
            "apply_us": [8, 9],
            "commit_us": 2,
            "slowest_peer_us": 8,
        }
        path = self.write("model", a, b)
        self.assertEqual(summarize([path], 2, 2)["worst_us"], 8)
        with self.assertRaises(ValueError):
            summarize([path], 2, 3)
        for change in ({"op": "A"}, {"commit_us": 10}, {"slowest_peer_us": 9}, {"seq": 3}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                summarize([self.write("bad", a, b | change)], 2, 2)

    def test_burst_starts_after_parent_and_resume_has_its_own_metric(self):
        b = {
            "seq": 2,
            "sender": 1,
            "op": "x",
            "peer_apply_upper_us": [3, 5],
            "commit_us": 2,
            "slowest_peer_upper_us": 3,
        }
        burst = self.write("burst", b)
        self.assertEqual(summarize([burst], 2, 1)["p99_us"], 3)
        row = {"trial": 1, "from": 0, "through": 200, "peer": 0, "converged": True, "elapsed_us": 8}
        r = self.write("resume", row)
        self.assertEqual(summarize([r], 2, 1)["trials_by_peer"], [1, 0])
        with self.assertRaises(ValueError):
            summarize([r, burst], 2, 2)
        with self.assertRaises(ValueError):
            summarize([self.write("bad", row | {"converged": False})], 2, 1)
