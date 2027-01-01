import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import cold_starts


class Starts(unittest.TestCase):
    def test_confidence(self):
        self.assertAlmostEqual(cold_starts.detection(3 / 130, 130), 0.952, places=3)

    def test_no_result_stops_at_first_miss(self):
        def run(*args, stdout, **kwargs):
            if stdout.name.endswith("-1.log"):
                stdout.write(b"test result: ok. 1 passed;")
            return cold_starts.sp.CompletedProcess([], 0)

        with tempfile.TemporaryDirectory() as work, patch("cold_starts.sp.run", run):
            self.assertEqual(cold_starts.check("test", "pair", 5, 0.1, Path(work)), 1)
            self.assertEqual(len(list(Path(work).glob("*.log"))), 2)
