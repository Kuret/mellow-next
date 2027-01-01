import hashlib
import io
import json
import os
import runpy
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

alpha = runpy.run_path(str(Path(__file__).resolve().parents[1] / "windows-ladybird.py"))


def blocker_result(report, code=0):
    def run(command, **kwargs):
        if "blocking" in command:
            kwargs["stdout"].write(report)
            kwargs["stderr"].write(b"fixture log")
        return subprocess.CompletedProcess(command, code)
    return run


class WindowsLadybird(unittest.TestCase):
    def test_window_discovers_the_packaged_helper_without_path_overrides(self):
        data = b"fixture"
        with (
            tempfile.TemporaryDirectory() as work,
            patch.dict(alpha["RUNTIME"], {"bin/ladybird.exe": hashlib.sha256(data).hexdigest()}, clear=True),
            patch.dict(os.environ, MELLOW_LADYBIRD_BROWSER="untrusted", MELLOW_LADYBIRD_RUNTIME="untrusted"),
            patch("sys.argv", ["windows-ladybird.py", "--github-runner", "--window"]),
            patch("subprocess.check_output") as build,
            patch("sys.stdout"),
            patch("subprocess.run") as run,
        ):
            root = Path(work)
            browser = root / "install/bin/ladybird.exe"
            browser.parent.mkdir(parents=True)
            browser.write_bytes(data)
            debug = root / "target/debug"
            program = debug / "build/mellow-desktop/123/out/mellow_desktop-123.exe"
            program.parent.mkdir(parents=True)
            program.write_bytes(b"desktop test")
            build.return_value = b'{"reason":"compiler-artifact","executable":null}\n' + json.dumps({
                "target": {"name": "mellow-desktop"},
                "profile": {"test": True},
                "executable": str(program),
            }).encode()
            helper = debug / "mellow-ladybird-browser.exe"
            helper.write_bytes(b"helper")

            def execute(args, **kwargs):
                if args[0] == "cargo":
                    return
                app = Path(args[0])
                self.assertEqual(app.read_bytes(), b"desktop test")
                self.assertEqual((app.parent / helper.name).read_bytes(), b"helper")
                self.assertEqual((app.parent / "ladybird/bin/ladybird.exe").read_bytes(), data)
                return subprocess.CompletedProcess(args, 0, stdout=b"test result: ok. 1 passed")

            run.side_effect = execute
            with patch.dict(alpha["main"].__globals__, ROOT=root, install=lambda: browser):
                alpha["main"]()
            self.assertIn("--no-run", build.call_args.args[0])
            self.assertIn("mellow-desktop", build.call_args.args[0])
            call = run.call_args
            self.assertFalse(Path(call.args[0][0]).exists())
            self.assertIn("browser::installed_ladybird::menu_opens_a_regular_ladybird_tab", call.args[0])
            self.assertNotIn("MELLOW_LADYBIRD_BROWSER", call.kwargs["env"])
            self.assertNotIn("MELLOW_LADYBIRD_RUNTIME", call.kwargs["env"])
            run.side_effect = None
            run.return_value = subprocess.CompletedProcess([], 0, stdout=b"test result: ok. 0 passed")
            with self.assertRaisesRegex(RuntimeError, "did not run"):
                alpha["check_window"]({}, browser, helper)

    def test_blocking_uses_the_verified_runtime_but_the_host_discovers_it(self):
        data = b"fixture"
        with (
            tempfile.TemporaryDirectory() as work,
            patch.dict(alpha["RUNTIME"], {"bin/ladybird.exe": hashlib.sha256(data).hexdigest()}, clear=True),
            patch.dict(os.environ, MELLOW_LADYBIRD_RUNTIME="untrusted", MELLOW_LADYBIRD_BROWSER="untrusted"),
            patch("sys.argv", ["windows-ladybird.py", "--github-runner"]),
            patch("sys.stdout"),
            patch("sys.stderr"),
            patch("subprocess.run") as run,
        ):
            root = Path(work)
            browser = root / "install/bin/ladybird.exe"
            browser.parent.mkdir(parents=True)
            browser.write_bytes(data)
            debug = root / "target/windows-ladybird/debug"
            debug.mkdir(parents=True)
            run.side_effect = blocker_result(b"test result: ok. 13 passed; 0 failed")
            with patch.dict(alpha["main"].__globals__, ROOT=root, install=lambda: browser):
                alpha["main"]()
            (blocking,) = [call for call in run.call_args_list if "blocking" in call.args[0]]
            for flag in ("--ignored", "--test-threads=1", "fixture-log"):
                self.assertIn(flag, blocking.args[0])
            runtime = Path(blocking.kwargs["env"]["MELLOW_LADYBIRD_RUNTIME"])
            self.assertEqual(runtime, debug / "ladybird/bin/ladybird.exe")
            self.assertEqual(runtime.read_bytes(), data)
            hosts = [call for call in run.call_args_list if "mellow-host" in call.args[0]]
            self.assertEqual(len(hosts), 2)
            for call in hosts:
                self.assertNotIn("MELLOW_LADYBIRD_RUNTIME", call.kwargs["env"])

    def test_blocking_rejects_an_incomplete_or_failed_run(self):
        with patch("sys.stdout") as output, patch("sys.stderr") as errors, patch("subprocess.run") as run:
            browser = Path("local/bin/ladybird.exe")
            run.side_effect = blocker_result(b"test result: ok. 12 passed; 0 failed")
            with self.assertRaisesRegex(RuntimeError, "13 Ladybird"):
                alpha["check_blocking"]({}, browser, [])
            self.assertEqual(run.call_args.kwargs["env"]["MELLOW_LADYBIRD_RUNTIME"], str(browser))
            failure = b"test result: FAILED. 13 passed; 1 failed"
            run.side_effect = blocker_result(failure, 1)
            with self.assertRaises(subprocess.CalledProcessError):
                alpha["check_blocking"]({}, browser, [])
            output.buffer.write.assert_called_with(failure)
            errors.buffer.write.assert_called_with(b"fixture log")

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
