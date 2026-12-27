import io
import json
import runpy
import sys
import unittest
from pathlib import Path
from unittest.mock import patch

scripts = Path(__file__).resolve().parents[1]
with patch.object(sys, "path", [str(scripts), *sys.path]):
    timing = runpy.run_path(str(scripts / "browser-timing.py"))


class TestBrowserTiming(unittest.TestCase):
    def setUp(self):
        self.label = set(range(120))
        self.empty = (self.label, set())
        self.inserted = (set(range(100, 220)), self.label)

    def test_only_a_complete_row_can_count(self):
        visible = timing["visible"]
        for transition in [
            (set(), self.label),
            (self.label, self.label),
            (set(), set()),
            (set(range(170, 240)), set()),
        ]:
            for opening in (True, False):
                self.assertFalse(visible(self.label, transition, opening))
        self.assertTrue(visible(self.label, self.empty, False))
        self.assertTrue(visible(self.label, self.inserted, True))
        self.assertFalse(visible(self.label, self.empty, True))
        self.assertFalse(visible(self.label, self.inserted, False))

    def test_all_clients_must_show_the_same_transition(self):
        measure = timing["measure_action"]
        trace = io.StringIO()
        frames = [
            (21000, 3, [self.inserted, self.empty, self.empty]),
            (45000, 4, [self.empty, self.inserted, self.empty]),
            (70000, 5, [self.empty, self.inserted, self.inserted]),
            (94000, 7, [self.inserted] * 3),
        ]
        sent = []
        with (
            patch.dict(measure.__globals__, capture=lambda _: frames.pop(0)),
            patch("time.monotonic_ns", return_value=1000),
        ):
            row = measure(
                trace, 1, 0, "open", [self.label] * 3, lambda: sent.append(True), {}
            )
        self.assertEqual(sent, [True])
        self.assertEqual(row["presented_us"], [93, 44, 69])
        self.assertEqual(row["sender_us"], 93)
        self.assertEqual(row["remote_us"], 69)
        self.assertEqual(row["elapsed_us"], 93)
        self.assertEqual(row["samples"], 4)
        self.assertEqual(json.loads(trace.getvalue()), row)

    def test_incomplete_edits_survive_in_the_trace(self):
        measure = timing["measure_action"]
        trace = io.StringIO()
        end = timing["TIMEOUT_US"] * 1000
        with (
            patch.dict(
                measure.__globals__,
                capture=lambda _: (end, 0, [self.inserted, self.empty]),
            ),
            patch("time.monotonic_ns", return_value=0),
            self.assertRaises(TimeoutError),
        ):
            measure(trace, 2, 1, "close", [self.label] * 2, lambda: None, {})
        row = json.loads(trace.getvalue())
        self.assertTrue(row["timeout"])
        self.assertIsNone(row["remote_us"])
        self.assertEqual(row["presented_us"], [None, end // 1000])

    def test_count_every_miss_including_exactly_one_second(self):
        rows = [{"elapsed_us": value} for value in [100000] * 98 + [1010000, 1000000]]
        summary = timing["describe"](rows)
        self.assertEqual(summary["p95_ms"], 100)
        self.assertEqual(summary["p99_ms"], 1000)
        self.assertEqual(summary["over_100ms"], 2)
        self.assertEqual(summary["second_misses"], 2)
