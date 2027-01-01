import io
import runpy
import sys
import tempfile
import unittest
from collections import Counter
from contextlib import redirect_stdout
from pathlib import Path
from types import SimpleNamespace

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))
smoke = runpy.run_path(SCRIPTS / "package-blocking-smoke.py")


class Diagnostics(unittest.TestCase):
    def test_completed_round_survives_reset_and_empty_dump(self):
        requests = Counter({"/Chromium": 1, "/control.js": 1})
        server = SimpleNamespace(seen=requests.copy(), round=1)
        with tempfile.TemporaryDirectory() as work, redirect_stdout(io.StringIO()) as output:
            log = Path(work) / "gecko.log"
            log.touch()
            smoke["check"](server, "/Chromium", "Gecko", lambda: smoke["ROUNDS"][1][0])
            self.assertEqual(server.seen, {})
            self.assertEqual(server.last, ("Gecko", requests))
            smoke["diagnostics"](server, log)
            self.assertIn("No output.", output.getvalue())
            self.assertIn("/control.js", output.getvalue())

    def test_dump_keeps_the_renderer_error(self):
        server = SimpleNamespace(seen=Counter(), last=None)
        with tempfile.TemporaryDirectory() as work, redirect_stdout(io.StringIO()) as output:
            log = Path(work) / "gecko.log"
            log.write_text("x" * 25000 + "Mellow renderer NotFoundError")
            smoke["diagnostics"](server, log)
            self.assertIn("Mellow renderer NotFoundError", output.getvalue())
            self.assertNotIn("x" * 20000, output.getvalue())
