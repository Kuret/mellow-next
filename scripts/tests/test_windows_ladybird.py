import hashlib
import io
import os
import runpy
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

alpha = runpy.run_path(str(Path(__file__).resolve().parents[1] / "windows-ladybird.py"))


class WindowsLadybird(unittest.TestCase):
    def test_only_a_hosted_runner_may_install(self):
        for env in [
            {},
            {"GITHUB_ACTIONS": "true", "RUNNER_ENVIRONMENT": "self-hosted"},
        ]:
            with (
                patch.dict(os.environ, env, clear=True),
                patch("urllib.request.urlopen") as get,
            ):
                with self.assertRaises(SystemExit):
                    alpha["install"]()
                get.assert_not_called()

    def test_an_unexpected_download_cannot_run(self):
        with (
            tempfile.TemporaryDirectory() as work,
            patch("subprocess.run") as run,
            patch("urllib.request.urlopen", return_value=io.BytesIO(b"wrong")),
        ):
            with self.assertRaisesRegex(SystemExit, "SHA-256"):
                alpha["download"](Path(work))
            run.assert_not_called()

    def test_verified_driver_lives_beside_the_other_helpers(self):
        data = b"fixture"
        with (
            tempfile.TemporaryDirectory() as work,
            patch("subprocess.run") as run,
            patch("urllib.request.urlopen", return_value=io.BytesIO(data)),
            patch.dict(
                alpha["download"].__globals__,
                SHA256=hashlib.sha256(data).hexdigest(),
            ),
        ):
            target = Path(work) / "Ladybird"
            self.assertEqual(
                alpha["download"](Path(work)),
                target / "bin" / "ladybird-driver.exe",
            )
            args = run.call_args.args[0]
            self.assertIn(f"/DIR={target}", args)
            self.assertIn("/CURRENTUSER", args)
            self.assertIn("/NORESTART", args)
