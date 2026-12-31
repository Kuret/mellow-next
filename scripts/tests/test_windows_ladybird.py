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
    def test_window_discovers_the_packaged_helper_without_path_overrides(self):
        data = b"fixture"
        with (
            tempfile.TemporaryDirectory() as work,
            patch.dict(alpha["RUNTIME"], {"bin/ladybird.exe": hashlib.sha256(data).hexdigest()}, clear=True),
            patch.dict(os.environ, MELLOW_LADYBIRD_BROWSER="untrusted", MELLOW_LADYBIRD_RUNTIME="untrusted"),
            patch("sys.argv", ["windows-ladybird.py", "--github-runner", "--window"]),
            patch("subprocess.run") as run,
        ):
            root = Path(work)
            browser = root / "install/bin/ladybird.exe"
            browser.parent.mkdir(parents=True)
            browser.write_bytes(data)
            debug = root / "target/debug"
            deps = debug / "deps"
            deps.mkdir(parents=True)
            helper = debug / "mellow-ladybird-browser.exe"
            helper.write_bytes(b"helper")
            with patch.dict(alpha["main"].__globals__, ROOT=root, install=lambda: browser):
                alpha["main"]()
            self.assertEqual((deps / helper.name).read_bytes(), b"helper")
            self.assertEqual((deps / "ladybird/bin/ladybird.exe").read_bytes(), data)
            call = run.call_args
            self.assertIn("mellow-desktop", call.args[0])
            self.assertIn("browser::installed_ladybird::menu_opens_a_regular_ladybird_tab", call.args[0])
            self.assertNotIn("MELLOW_LADYBIRD_BROWSER", call.kwargs["env"])
            self.assertNotIn("MELLOW_LADYBIRD_RUNTIME", call.kwargs["env"])

    def test_stage_only_the_files_used_by_the_packaged_browser(self):
        files = alpha["RUNTIME"]
        self.assertIn("bin/ladybird-render.exe", files)
        self.assertIn("share/Lagom/ladybird/LICENSES.txt.br", files)
        self.assertNotIn("bin/ladybird-driver.exe", files)
        self.assertEqual(len(files), len({key.casefold() for key in files}))
        with tempfile.TemporaryDirectory() as root:
            src = Path(root) / "installation"
            out = Path(root) / "ladybird"
            (src / "bin").mkdir(parents=True)
            (src / "bin" / "ladybird-driver.exe").write_bytes(b"driver")
            browser = src / "bin" / "ladybird.exe"
            with patch.dict(files, {"bin/ladybird.exe": hashlib.sha256(b"pinned").hexdigest()}, clear=True):
                with self.assertRaisesRegex(ValueError, "Missing"):
                    alpha["stage"](src, out)
                browser.write_bytes(b"wrong")
                with self.assertRaisesRegex(ValueError, "doesn’t match"):
                    alpha["stage"](src, out)
                self.assertFalse(out.exists())
                browser.write_bytes(b"pinned")
                alpha["stage"](src, out)
                self.assertEqual((out / "bin" / "ladybird.exe").read_bytes(), b"pinned")
                self.assertFalse((out / "bin" / "ladybird-driver.exe").exists())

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

    def test_verified_browser_lives_beside_the_other_helpers(self):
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
                target / "bin" / "ladybird.exe",
            )
            args = run.call_args.args[0]
            self.assertIn(f"/DIR={target}", args)
            self.assertIn("/CURRENTUSER", args)
            self.assertIn("/NORESTART", args)
