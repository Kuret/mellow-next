import importlib.util
import runpy
import sys
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

scripts = Path(__file__).resolve().parents[1]


@unittest.skipUnless(
    importlib.util.find_spec("Xlib") and importlib.util.find_spec("PIL"),
    "Install python-xlib and Pillow for the Windows and Linux timing test.",
)
class TestCrossTiming(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        with patch.object(sys, "path", [str(scripts), *sys.path]):
            cls.driver = runpy.run_path(str(scripts / "cross-timing.py"))

    def test_pairs_cross_platforms_in_both_directions(self):
        for count in (2, 5):
            links = set()
            for i in range(count * (count - 1)):
                source = i % count
                links.add((source, self.driver["destination"](i, source, count)))
            self.assertEqual(
                links,
                {(0, n) for n in range(1, count)} | {(n, 0) for n in range(1, count)},
            )

    def test_active_window_must_also_receive_keys(self):
        focused = self.driver["has_input_focus"]
        manager = Mock()
        active = manager.get_full_property.return_value
        with patch.object(self.driver["sp"], "run") as query:
            active.value = [8]
            self.assertFalse(focused(manager, 42, "7"))
            query.assert_not_called()
            active.value = [7]
            query.return_value = SimpleNamespace(returncode=0, stdout=b"8\n")
            self.assertFalse(focused(manager, 42, "7"))
            query.return_value = SimpleNamespace(returncode=1, stdout=b"")
            self.assertFalse(focused(manager, 42, "7"))
            query.return_value = SimpleNamespace(returncode=0, stdout=b"7\n")
            self.assertTrue(focused(manager, 42, "7"))

    def test_read_only_the_requested_revision_with_all_expected_replies(self):
        parse = self.driver["parse_replies"]
        text = "Revision 12 · 4 of 4 replied · Slowest 387 ms"
        self.assertEqual(parse(text, 12, 4), 387)
        self.assertIsNone(parse(text, 1, 4))
        self.assertIsNone(parse(text, 12, 1))
        self.assertIsNone(parse("Revision 12 · No replies yet", 12, 1))
        self.assertIsNone(parse("Revision 12 · 1 of 4 replied · Slowest 19 ms", 12, 1))
        self.assertIsNone(parse("Revision 12 · 1 reply · Slowest 19 ms", 12, 1))
        self.assertEqual(parse("Revision 3 - 1 of 1 replied - Slowest 32 ms", 3, 1), 32)

    def test_one_capture_compensates_for_the_two_frame_heights(self):
        shot = Mock()
        connection = Mock()
        connection.screen.return_value.root.get_image = shot
        positions = [(3, 10), (200, 21)]
        capture = self.driver["sampler"](connection, positions)
        height = 11 + self.driver["STEP"] + self.driver["ROWS"]
        data = bytearray(height * 300 * 4)
        for x, y in positions:
            for j in range(10):
                for i in range(30, 40):
                    data[4 * ((y - 10 + j) * 300 + x + i) + 1] = 250
        shot.return_value = SimpleNamespace(data=bytes(data), depth=24)
        with patch("time.monotonic_ns", side_effect=[1000, 12000]):
            end, cost, frames = capture(2)
        shot.assert_called_once()
        self.assertEqual((end, cost), (12000, 11))
        self.assertEqual(frames[0], frames[1])
        self.assertEqual(tuple(map(len, frames[0])), (100, 0))
        shot.return_value.depth = 16
        with self.assertRaises(RuntimeError):
            capture(2)
