import csv
import io
import runpy
import shutil
import subprocess as sp
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

SCRIPTS = Path(__file__).resolve().parents[1]
camera = runpy.run_path(str(SCRIPTS / "camera-timing.py"))
marks = SimpleNamespace(**runpy.run_path(str(SCRIPTS / "camera_marks.py")))
dark = bytes([20] * marks.SIZE)
lit = bytes([180] * marks.SIZE)
half = dark[: marks.SIZE // 2] + lit[marks.SIZE // 2 :]


def declare(text, devices=2, length=100):
    return marks.script(
        io.StringIO("edit,sender,gesture,reference\n" + text),
        devices,
        length,
        camera["bounds"],
    )


def measure(images):
    notes = declare("1,1,7,2")
    frames = [(lit, value) for value in [lit] * 3 + [dark] * 4 + images]
    return marks.suggest(notes, 2, iter(frames), len(frames))[0][-1]


class FrameMarks(unittest.TestCase):
    def test_require_a_confirmed_target_and_keep_the_range_for_partial_changes(self):
        self.assertEqual(measure([lit] * 3), "7")
        self.assertEqual(measure([dark, half, half, lit, lit, lit]), "7:10")
        self.assertEqual(measure([dark, lit, dark] + [lit] * 3), "10")
        self.assertEqual(measure([bytes([181] * marks.SIZE)] * 4), "7")
        for frames in (
            [lit] * 2,
            [half] * 10,
            [dark] * 12,
            [lit] * 3 + [dark] + [lit] * 9,
        ):
            self.assertEqual(measure(frames), "unclear")

    def test_unsettled_motion_low_contrast_invalid_target_and_reordered_decodes(self):
        notes = declare("1,1,7,2")
        for before in (
            [lit] * 3,
            [bytes([156] * marks.SIZE)] * 3,
            [dark, half, dark],
            [lit[0:4] + dark[4:]] * 2 + [half],
        ):
            sample = [(lit, v) for v in [lit] * 3 + before + [lit] * 4]
            self.assertEqual(
                marks.suggest(notes, 2, iter(sample), 10)[0][-1], "unclear"
            )
        for left in ([dark, lit, lit], [dark, dark, lit], [dark] * 3):
            sample = [(lit, v) for v in left + [dark] * 3 + [lit] * 4]
            self.assertEqual(
                marks.suggest(notes, 2, iter(sample), 10)[0][-1], "unclear"
            )
        for length in (4, 9, 11):
            with self.assertRaisesRegex(ValueError, "timestamps"):
                marks.suggest(notes, 2, iter(sample), length)

    def test_dimming_after_a_stable_text_change_is_not_another_edit(self):
        quiet = bytes([230] * marks.SIZE)
        dimmed = bytes([179] * marks.SIZE)
        label = dark[:40] + quiet[40:]
        script = declare("1,1,7,2")

        def mark(before, final):
            sample = [
                (quiet, v) for v in [quiet] * 3 + [before] * 4 + [quiet] * 3 + final
            ]
            return marks.suggest(script, 2, iter(sample), len(sample))[0][-1]

        self.assertEqual(mark(label, [dimmed] * 5), "7")
        self.assertEqual(mark(label, [dimmed] * 5 + [quiet] * 4), "7")
        self.assertEqual(mark(dimmed, [dimmed] * 5), "unclear")
        self.assertEqual(mark(label, [dimmed] * 3 + [label] * 2), "unclear")
        self.assertEqual(mark(label, [dimmed] * 3 + [half] * 2), "unclear")

    def test_every_peer_uses_its_own_reference_and_the_sender_rotates(self):
        quiet = dark, lit, dark, lit, dark
        tab = lit, dark, lit, dark, lit
        sample = [quiet] * 4 + [tab] * 4 + [quiet] * 4
        sample += [(lit, lit, dark, dark, dark), (lit, dark, half, dark, dark)]
        sample += [tab] * 6 + [quiet] * 6
        notes = declare("1,2,11:13,7\n2,1,20,3\n", 5)
        rows = marks.suggest(notes, 5, iter(sample), len(sample))
        self.assertEqual(
            rows,
            [
                [1, 2, "11:13", "12", "-", "12:14", "12", "14"],
                [2, 1, "20", "-", "20", "20", "20", "20"],
            ],
        )

    def test_invalid_areas_and_notes(self):
        box = (0, 0, 50, 24)
        for boxes in (
            [box],
            [box, box],
            [box, (49, 23, 50, 24)],
            [box, (-99, 0, 90, 30)],
            [box, (50, 0, 31, 20)],
            [box, (50, 0, 40, 11)],
            [box, (30000, 0, 3000, 12)],
            [(0, i * 40, 50, 30) for i in range(6)],
        ):
            with self.assertRaises(ValueError):
                marks.overlays(boxes)
        self.assertIn("drawbox=", marks.overlays([box, (50, 0, 64, 28)]))
        for value in (
            "",
            "1,0,6,2",
            "1,3,6,2",
            "1,1,5,1",
            "1,1,1,0",
            "1,1,24,23",
            "1,1,100,2",
            "2,1,5,2",
            "1,2,6,00A",
            "1,2,6,2\n2,1,14,9",
            "1,1,5:7,2\n2,2,7,2",
        ):
            with self.assertRaises(ValueError):
                declare(value)


@unittest.skipUnless(
    shutil.which("ffmpeg") and shutil.which("ffprobe"), "FFmpeg needed"
)
class VideoMarks(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.movie = self.root / "no copy.mp4"
        self.path = self.root / "gesture.csv"
        self.notes = self.root / "review.csv"
        self.path.write_text("edit,sender,gesture,reference\n1,1,10,5\n2,2,18,2\n")
        # A known dark and light state on both panels, then the actual edits.
        # The input is recorded with a gap in its timeline at frame 12.
        frames = b""
        for i in range(28):
            a = 210 if 3 <= i <= 5 or 10 <= i < 21 else 20
            b = 210 if 3 <= i <= 5 or 13 <= i < 18 else 20
            row = bytes([a] * 64 + [b] * 64)
            frames += row * 36
        sp.run(
            [
                "ffmpeg",
                "-v",
                "error",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "gray",
                "-s",
                "128x36",
                "-r",
                "100",
                "-i",
                "pipe:0",
                "-vf",
                "setpts='if(gte(N,12),N+2,N)'",
                "-fps_mode",
                "passthrough",
                "-c:v",
                "mpeg4",
                "-q:v",
                "1",
                str(self.movie),
            ],
            input=frames,
            check=True,
        )

    def run_tool(self, *args):
        return sp.run(
            [sys.executable, "-B", str(SCRIPTS / "camera-timing.py"), *args],
            check=False,
            capture_output=True,
            text=True,
            cwd=self.root,
        )

    def propose(self, x="64"):
        return self.run_tool(
            "suggest",
            self.movie,
            self.path,
            "--area",
            "0",
            "0",
            "64",
            "36",
            "--area",
            x,
            "0",
            "64",
            "36",
            "--out",
            self.notes,
        )

    def test_variable_intervals_and_no_overwrite(self):
        result = self.propose()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, "")
        with self.notes.open(newline="") as stream:
            self.assertEqual(
                list(csv.reader(stream)),
                [
                    ["edit", "sender", "gesture", "1", "2"],
                    ["1", "1", "10", "-", "13"],
                    ["2", "2", "18", "21", "-"],
                ],
            )
        report = camera["score"]([(self.movie, self.notes)], 2, 0, True)
        self.assertEqual([row["upper_us"] for row in report["events"]], [60000, 40000])
        saved = self.notes.read_bytes()
        self.assertEqual(self.propose().returncode, 2)
        self.assertEqual(self.notes.read_bytes(), saved)
        self.assertEqual(len(list(self.root.iterdir())), 3)

    def test_unreadable_region_fails_and_ambiguous_measurements_stay_in_score(self):
        self.assertEqual(self.propose("65").returncode, 2)
        self.assertFalse(self.notes.exists())
        self.path.write_text("edit,sender,gesture,reference\n1,1,10,2\n")
        result = self.propose()
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("unclear", self.notes.read_text())
        self.assertEqual(
            camera["score"]([(self.movie, self.notes)], 1, 0, False)[
                "incomplete_edits"
            ],
            1,
        )
