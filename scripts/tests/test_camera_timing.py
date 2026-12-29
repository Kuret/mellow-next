import io
import json
import runpy
import subprocess as sp
import tempfile
import unittest
from fractions import Fraction
from pathlib import Path
from unittest.mock import patch

camera = runpy.run_path(str(Path(__file__).resolve().parents[1] / "camera-timing.py"))


def observations(marks, margin=0, step=10000):
    return list(
        camera["edits"](io.StringIO(marks), [i * step for i in range(600)], margin)
    )


class CameraTiming(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.movie = Path(directory.name) / "signal.MOV"
        self.movie.touch()

    def probe(self, pts, time_base="1/60000", stderr=b""):
        return patch(
            "subprocess.run",
            return_value=sp.CompletedProcess(
                [],
                0,
                json.dumps(
                    {
                        "streams": [{"time_base": time_base}],
                        "frames": [{"pts": n} if n is not None else {} for n in pts],
                    }
                ).encode(),
                stderr,
            ),
        )

    def test_use_original_timebase_and_variable_frame_intervals(self):
        with self.probe([-4504, -3503, -500, 501]) as probe:
            times = camera["timestamps"](self.movie)
        self.assertIn("V:0", probe.call_args.args[0])
        self.assertEqual(
            times, [0, Fraction(50050, 3), Fraction(200200, 3), Fraction(250250, 3)]
        )
        (mark,) = camera["edits"](
            io.StringIO("edit,sender,gesture,1,2\n1,1,1,-,3\n"), times, 37
        )
        self.assertEqual((mark["lower_us"], mark["upper_us"]), (50013, 83454))

    def test_do_not_guess_when_the_recording_is_incomplete(self):
        for pts in ([], [0], [1, 1], [1, 2, 0], [1, None], [0, "4"], [False, 1]):
            with self.subTest(pts=pts), self.probe(pts), self.assertRaises(ValueError):
                camera["timestamps"](self.movie)
        with self.probe([0, 1], "0/1"), self.assertRaises(ValueError):
            camera["timestamps"](self.movie)
        with self.probe([0, 1], stderr=b"frame"), self.assertRaises(ValueError):
            camera["timestamps"](self.movie)

    def test_each_end_of_the_range_can_be_set_by_a_different_peer(self):
        (row,) = observations(
            "edit,sender,gesture,1,2,3,4,5\n1,3,10:12,18,16:23,-,15:21,23\n", 9
        )
        self.assertEqual(row["last_seen"], [2, 5])
        self.assertEqual((row["lower_us"], row["upper_us"]), (99991, 130009))
        (row,) = observations(
            "edit,sender,gesture,1,2,3,4,5\n1,3,10:12,18,16:23,-,15:21,16\n", 9
        )
        self.assertEqual((row["lower_us"], row["upper_us"]), (49991, 130009))

    def test_zero_delay_and_thresholds_include_the_frame_uncertainty(self):
        rows = observations(
            "edit,sender,gesture,1,2\n1,1,10,-,10\n2,2,21,30,-\n3,2,40,141,-\n"
        )
        report = camera["summarize"](rows, 3)
        self.assertEqual((rows[0]["lower_us"], rows[0]["upper_us"]), (0, 10000))
        self.assertEqual(report["within_ms"][100], {"confirmed": 2, "ruled_out": 1})
        self.assertEqual(report["at_least_one_second"], 1)
        self.assertEqual(report["possible_one_second_misses"], 1)

    def test_incomplete_edits_stay_in_the_denominator(self):
        rows = observations(
            "edit,sender,gesture,1,2,3\n1,1,1,-,timeout,22\n2,3,24,suspended,unclear,-\n3,2,25,26,-,disconnected\n"
        )
        rows.extend(observations("edit,sender,gesture,1,2,3\n1,3,1,2,3,-\n") * 57)
        report = camera["summarize"](rows, 60)
        self.assertEqual(report["incomplete_edits"], 3)
        self.assertEqual(
            report["missing_observations"], dict.fromkeys(camera["MISSING"], 1)
        )
        self.assertEqual(report["slowest_peer"]["p95"]["upper_us"], 30000)
        self.assertIsNone(report["slowest_peer"]["p99"]["upper_us"])
        self.assertEqual(report["possible_one_second_misses"], 3)
        self.assertEqual(report["within_ms"][100], {"confirmed": 57, "ruled_out": 1})
        self.assertEqual(report["by_sender"], {1: 1, 2: 1, 3: 58})

    def test_check_orders_ranges_and_sender_columns(self):
        for marks in (
            "1,1,0,-,3",
            "1,1,1,-,600",
            "1,1,1,2,-",
            "1,1,5:4,-,6",
            "1,1,5,-,3",
            "1,0,1,-,3",
            "1,1,1,-,",
            "1,2,1,-,3,4",
            "2,1,1,-,2",
            "1,1,1,-,2\n1,1,3,-,4",
            "1,1,1,-,7\n2,2,4,5,-",
        ):
            with (
                self.subTest(marks=marks),
                self.assertRaisesRegex(ValueError, "CSV line "),
            ):
                observations("edit,sender,gesture,1,2\n" + marks)
        for header in (
            "",
            "edit,sender,gesture,1",
            "edit,sender,gesture,1,1",
            "edit,sender,gesture,1,2,3,4,5,6",
        ):
            with self.subTest(header=header), self.assertRaises(ValueError):
                observations(header)

    def test_across_clips_reject_duplicate_sources_missing_edits_and_mixed_sizes(self):
        collect = camera["score"]
        table = self.movie.with_suffix(".csv")
        table.write_text("edit,sender,gesture,1,2\n1,1,1,-,2\n", encoding="utf-8-sig")
        alias = self.movie.with_name("copy.mov")
        alias.hardlink_to(self.movie)
        clips = [(self.movie, table), (alias, table)]
        with self.probe([0, 1, 2]), self.assertRaisesRegex(ValueError, "only once"):
            collect(clips, 2, 0, False)
        alias.unlink()
        alias.touch()
        with self.probe([0, 1, 2]), self.assertRaisesRegex(ValueError, "Expected"):
            collect(clips, 3, 0, False)
        with self.probe([0, 1, 2]):
            result = collect(clips, 2, 0, True)
        self.assertEqual([row["clip"] for row in result["events"]], [1, 2])
        more = alias.with_suffix(".csv")
        more.write_text("edit,sender,gesture,1,2,3\n1,1,1,-,2,2\n")
        with self.probe([0, 1, 2]), self.assertRaisesRegex(ValueError, "same number"):
            collect([clips[0], (alias, more)], 2, 0, False)
