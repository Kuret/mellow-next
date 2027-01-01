import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import wine_lanes


class Lanes(unittest.TestCase):
    def test_longest_first(self):
        lanes, alone = wine_lanes.partition(
            ["small", "focus::one", "big", "medium"], ["focus::"],
            {"small": 2, "big": 10, "medium": 8}, 2,
        )
        self.assertEqual(lanes, [["big"], ["medium", "small"]])
        self.assertEqual(alone, ["focus::one"])

    @patch("wine_lanes.time.monotonic", return_value=45)
    def test_timing(self, _):
        results = {}
        for result in (b"ok", b"FAILED"):
            wine_lanes.record(b"test pane ... " + result + b"\r\n", 42, results)
            self.assertEqual(results, {"pane": [result.decode(), 3]})

    def test_clone_redirects_home_after_template_rename(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            (root / "wine").mkdir()
            (root / "home-path").write_text(str(root / "old/home"))
            (root / "wine/docs").symlink_to(root / "old/home/Documents")
            (root / "lane").mkdir()
            wine_lanes.clone(root, root / "lane")
            self.assertEqual((root / "lane/wine/docs").resolve(strict=True),
                             root / "lane/home/Documents")
