import io
import json
import os
import runpy
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

scripts = Path(__file__).resolve().parents[1]
with patch.object(sys, "path", [str(scripts), *sys.path]):
    timing = runpy.run_path(str(scripts / "browser-timing.py"))
    from browser_stages import marks, stage_capture

ENV = "MELLOW_LOCAL_STAGES"
OP = "abc123de" * 4
ALT = "7f" * 16


def line(event, timestamp, tag=OP):
    return f"mellow-stage-v1 {event} {tag} {timestamp}\n".encode()


class TrialStages(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(patch.dict(os.environ))
        os.environ.pop(ENV, None)

    def test_scoped_nonce_and_opt_in(self):
        with stage_capture(self.root, False) as disabled:
            self.assertIsNone(disabled)
            self.assertNotIn(ENV, os.environ)
        with stage_capture(self.root, True):
            first = os.environ[ENV]
            self.assertEqual(len(first), 32)
        self.assertNotIn(ENV, os.environ)
        os.environ[ENV] = "previous"
        with self.assertRaises(RuntimeError), stage_capture(self.root, True):
            self.assertNotEqual(first, os.environ[ENV])
            raise RuntimeError
        self.assertEqual(os.environ[ENV], "previous")

    def test_partial_lines_and_time_boundaries(self):
        marker = line("relayed", 7)
        stream = io.BytesIO(b"noise\n" + line("saved", 4) + marker[:-1])
        self.assertEqual(list(marks(stream, 5, 6)), [])
        current = stream.tell()
        stream.seek(0, 2)
        stream.write(b"\n" + line("relayed", 8) + line("relayed", 10))
        stream.seek(current)
        self.assertEqual(
            list(marks(stream, 7, 8)),
            [(b"relayed", OP.encode(), 7), (b"relayed", OP.encode(), 8)],
        )
        self.assertEqual(list(marks(stream, 7, 10)), [])

    def logs(self, **changes):
        capture = self.enterContext(stage_capture(self.root, True))
        data = {
            "peer-1": line("saved", 1010)
            + line("applied", 8000)
            + line("saved", 9000, ALT),
            "peer-2": line("applied", 6150),
            "peer-3": line("applied", 3250, ALT) + line("applied", 4500),
            "relay": line("relayed", 2020) + line("relayed", 3120, ALT),
        }
        for name, value in (data | changes).items():
            (self.root / name).write_bytes(value)
        capture.attach([13, 12, 14], [{"pid": pid} for pid in (14, 13, 12)])
        return capture

    def test_reject_repeated_window(self):
        with stage_capture(self.root, True) as capture, self.assertRaises(ValueError):
            capture.attach([1, 2], [{"pid": 2}, {"pid": 2}])

    def test_correlates_same_operation_in_screen_order(self):
        record = {"sender": 2, "presented_us": [12, 4, 9]}
        self.logs().observe(record, 1000, 13000)
        self.assertEqual(record["saved_us"], 0)
        self.assertEqual(record["relay_us"], 1)
        self.assertEqual(record["applied_us"], [3, None, 5])
        self.assertEqual(record["last_apply_us"], 5)
        self.assertEqual(record["save_to_relay_us"], 1)
        self.assertEqual(record["max_paint_delay_us"], 9)
        self.assertNotIn(OP, json.dumps(record))
        self.assertNotIn(ALT, json.dumps(record))

    def test_ambiguous_stale_or_unordered(self):
        for name, value in (
            ("relay", b""),
            ("relay", line("relayed", 3020, ALT)),
            ("relay", line("relayed", 3020) * 2),
            ("relay", line("relayed", 1005)),
            ("peer-1", line("saved", 850)),
            ("peer-1", line("saved", 1090) + line("saved", 1800, ALT)),
            ("peer-2", line("applied", 2019)),
            ("peer-2", line("applied", 11000)),
            ("peer-3", line("applied", 2010, ALT)),
        ):
            with self.subTest(name=name, line=value), self.assertRaises(ValueError):
                self.logs(**{name: value}).observe(
                    {"sender": 2, "presented_us": [12, 4, 9]}, 1000, 13000
                )

    def test_missing_stage_keeps_the_visible_result(self):
        trace = io.StringIO()
        measure = timing["measure_visible"]
        clock = Mock()
        clock.monotonic_ns.return_value = 1000
        with patch.dict(measure.__globals__, time=clock), self.assertRaises(ValueError):
            measure(
                trace,
                1,
                1,
                "open",
                3,
                lambda: None,
                {},
                lambda: (13000, 25, [True] * 3),
                stages=self.logs(relay=b"", **{"peer-1": line("saved", 1010)}),
            )
        row = json.loads(trace.getvalue())
        self.assertIn("relay commit", row["stage_error"])
        self.assertEqual(row["presented_us"], [12] * 3)
        self.assertEqual(row["saved_us"], 0)
        self.assertFalse(row["timeout"])
        self.assertNotIn(OP, trace.getvalue())

    def test_timeout_remains_a_timeout(self):
        trace = io.StringIO()
        measure = timing["measure_visible"]
        clock = Mock()
        clock.monotonic_ns.return_value = 1000
        stages = Mock()
        with (
            patch.dict(measure.__globals__, time=clock),
            self.assertRaises(TimeoutError),
        ):
            measure(
                trace,
                1,
                0,
                "close",
                2,
                lambda: None,
                {},
                lambda: (1000 + timing["TIMEOUT_US"] * 1000, 25, [True, False]),
                stages=stages,
            )
        self.assertTrue(json.loads(trace.getvalue())["timeout"])
        stages.observe.assert_not_called()

    def test_does_not_claim_one_stage_per_batched_action(self):
        for flag in ["--resume", "--hidden", "--upload", "--pairs"]:
            args = [
                "driver",
                "--clients",
                "2",
                "--trace",
                "unused",
                "--stages",
                flag,
                "1",
            ]
            if flag == "--pairs":
                os.environ["MELLOW_TEST_HANDOFF"] = "1"
            error = io.StringIO()
            with (
                self.subTest(flag),
                patch.object(sys, "argv", args),
                patch.object(sys, "stderr", error),
                self.assertRaises(SystemExit),
            ):
                timing["main"]()
            self.assertIn("Use --stages", error.getvalue())
