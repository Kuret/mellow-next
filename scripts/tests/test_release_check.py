import contextlib
import io
import json
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import release_check as checks
import release_jobs as jobs
import wine_lanes


class Inputs(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.binary = self.root / "test.exe"
        self.binary.write_bytes(b"first")
        self.sources = {"fixture.html": "a", "smoke.py": "b"}
        self.spec = dict(command="test", inputs=["*.html", "smoke.py"], binary=True,
                         artifacts={"win": ["cef/*"]})
        self.entries = {"cef/helper": "v1", "other.exe": "v1"}

    def digest(self):
        return checks.digest(self.spec, self.sources,
                             {"win": (self.entries, ["other.exe"])}, self.binary)

    def test_only_declared_package_contents_matter(self):
        key = self.digest()
        self.assertIsNotNone(key)
        self.entries["other.exe"] = "v2"
        self.assertEqual(self.digest(), key)
        self.entries["cef/helper"] = "v2"
        self.assertNotEqual(self.digest(), key)

    def test_binary_fixture_command_and_names_matter(self):
        for change in (lambda: self.binary.write_bytes(b"second"),
                       lambda: self.sources.update({"fixture.html": "changed"}),
                       lambda: self.spec.update(command="test --all"),
                       lambda: self.entries.update({"cef/new": "v1"})):
            previous = self.digest()
            change()
            self.assertNotEqual(previous, self.digest())

    def test_unknown_or_missing_input_disables_reuse(self):
        self.entries["new.dll"] = "v1"
        self.assertIsNone(self.digest())
        del self.entries["new.dll"]
        self.sources["smoke.py"] = None
        self.assertIsNone(self.digest())
        del self.sources["smoke.py"]
        self.assertIsNone(self.digest())
        self.spec["inputs"] = []
        self.assertIsNone(self.digest())

    def test_zip_content(self):
        archive = self.root / "w.zip"
        with zipfile.ZipFile(archive, "w") as package:
            package.writestr("lib/test.exe", b"first")
        self.assertEqual(checks.members(archive)["lib/test.exe"][1], checks.sha(self.binary))

    def test_final_excludes_local_password_helpers(self):
        for name in ("Mellow-Next/mellow-passwords", "MELLOW-PASSWORDS.EXE"):
            archive = self.root / "private.zip"
            with zipfile.ZipFile(archive, "w") as package:
                package.writestr(name, b"local")
            self.assertIn(name, checks.members(archive))
            with self.subTest(name), self.assertRaisesRegex(ValueError, "mellow-passwords"):
                checks.members(archive, final=True)

    def test_reuse_requires_evidence(self):
        row = dict(digest="v1", result="pass", log=str(self.binary))
        self.assertTrue(checks.reusable(row, "v1"))
        self.assertFalse(checks.reusable(row, "v1", force=True))
        self.assertFalse(checks.reusable(row, "v2"))
        self.assertFalse(checks.reusable(row, None))
        self.assertFalse(checks.reusable({**row, "result": "flaky"}, "v1"))
        self.binary.unlink()
        self.assertFalse(checks.reusable(row, "v1"))

    def test_summary(self):
        rows = [dict(suite="one", tests=2, result="pass", seconds=3.0, log="one.log", run="rerun")]
        with contextlib.redirect_stdout(io.StringIO()):
            checks.summary(self.root, "abc", rows, {"win": "sum"})
        data = json.loads((self.root / "summary.json").read_text())
        self.assertEqual(data["results"], rows)
        self.assertEqual(data["sha256"]["win"], "sum")
        self.assertIn("one.log", (self.root / "summary.md").read_text())


class Verification(unittest.TestCase):
    def test_passing_exit_without_tests_is_not_a_pass(self):
        for report, output in [("rust", "test result: ok. 1 passed;"),
                               ("node", "# pass 1"), ("python", "Ran 1 test in 1s"),
                               ("lanes", "Windows tests: 1 failed: [] flaky: []"),
                               ("^Window check passed", "Window check passed.")]:
            spec = dict(report=report, minimum=1)
            with self.subTest(report=report):
                self.assertEqual(checks.verdict(spec, 0, output), ("pass", 1))
                self.assertEqual(checks.verdict(spec, 1, output), ("fail", 1))
                self.assertEqual(checks.verdict(spec, 0, "noise"), ("fail", 0))
                self.assertEqual(checks.verdict({**spec, "minimum": 2}, 0, output), ("fail", 1))

    def test_android_discovery_and_executed_counts(self):
        spec = dict(report="android", minimum=520, discovered=529)
        for counts, result in [("520 of 529", "pass"), ("519 of 529", "fail"),
                               ("520 of 528", "fail")]:
            self.assertEqual(checks.verdict(spec, 0, "Android tests: " + counts)[0], result)

    def test_admission_reserves_memory(self):
        self.assertTrue(jobs.fits(10, 10, lambda: 32 * jobs.GIB))
        self.assertFalse(jobs.fits(10, 10, lambda: 32 * jobs.GIB - 1))
        spec = dict(memory=10, seconds=100, parallel=True)
        self.assertEqual(list(checks.schedule({"a": spec}, 2, self.fail, lambda n: n,
                                              reader=lambda *_: False)), ["a"])

    def test_tiers(self):
        config = json.loads(checks.CONFIG.read_text())
        suites = checks.expand(config)
        gecko, _ = checks.select(suites, "candidate", ["helpers/gecko/profile.js"])
        self.assertIn("linux-web", gecko)
        self.assertNotIn("android-unit", gecko)
        self.assertFalse(suites["javascript"]["artifacts"])
        self.assertFalse(suites["android-unit"]["artifacts"])
        self.assertIn("matcher", checks.select(suites, "change", ["crates/compare/src/lib.rs"])[0])
        self.assertNotIn("matcher", checks.select(suites, "change", ["docs/BUILD.md"])[0])
        chosen, unknown = checks.select(suites, "candidate", ["new-platform/code"])
        self.assertTrue(unknown)
        self.assertIn("windows-general", chosen)
        self.assertNotIn("linux-cold", checks.select(suites, "final")[0])
        self.assertIn("linux-cold", checks.select(suites, "nightly")[0])
        self.assertNotIn("windows-general", checks.select(suites, "candidate")[0])
        for spec in suites.values():
            self.assertTrue(set(spec["artifacts"]) <= set(config["artifacts"]))
            self.assertTrue(spec["inputs"])

    def test_first_webkit_tab_runs_against_the_candidate_package(self):
        suites = checks.expand(json.loads(checks.CONFIG.read_text()))
        script = "scripts/webkit-ahead-smoke.py"
        selected, unknown = checks.select(suites, "candidate", [script])
        self.assertFalse(unknown)
        spec = selected["webkit-ahead"]
        self.assertEqual(spec["tier"], "candidate")
        self.assertEqual(spec["command"].split(), ["python3", script])
        self.assertIn(script, spec["inputs"])
        self.assertIn("scripts/*_test.py", spec["inputs"])
        for field in ("artifacts", "env", "report"):
            self.assertEqual(spec[field], suites["webkit-tools"][field])
        self.assertEqual(checks.verdict(spec, 0, "Window check passed."), ("pass", 1))
        self.assertEqual(checks.verdict(spec, 0, "lists ready"), ("fail", 0))

    def test_parallel_failure_cannot_turn_green(self):
        cold, warmed = "warm-1", []

        def fake(cmd, log, memory):
            if "--list-tests" in cmd:
                log.write_text("a: test\nb: test\n")
                return 0, 1
            if "--prepare" in cmd:
                return 0, 1
            if "--warm" in cmd:
                warmed.append(cmd[-1])
                log.write_text("code c0000005" if log.stem == cold else "")
                return int(log.stem == cold), 1
            name = cmd[-1]
            fail = name == "a" and log.stem.startswith("lane-")
            Path(cmd[cmd.index("--report") + 1]).write_text(
                json.dumps({name: ["FAILED" if fail else "ok", 1]}))
            return int(fail), 1

        with (tempfile.TemporaryDirectory() as work, patch("wine_lanes.execute", fake),
              patch("wine_lanes.sp.check_output", return_value=b"wine"),
              patch("wine_lanes.fits", return_value=True), contextlib.redirect_stdout(io.StringIO())):
            root = Path(work)
            archive = root / "win.zip"
            archive.write_bytes(b"example")
            spec = dict(memory=10, minimum=2, serial=[], warm="g")
            self.assertEqual(wine_lanes.run(archive, "test", 2, root, root / "state", spec), 1)
            result = json.loads((root / "lanes.json").read_text())
            self.assertEqual(result["flaky"], ["a"])
            self.assertEqual(result["attempts"][0]["failed"], ["a"])
            self.assertEqual(result["attempts"][-1]["lane"], "retry-1")
            self.assertEqual([(x["passed"], x["crash"]) for x in result["warm"]],
                             [(False, True), (True, False)])
            # A prepared prefix stays warm. One that never starts Gecko is not kept.
            wine_lanes.run(archive, "test", 2, root, root / "state", spec)
            self.assertEqual(warmed, ["g", "g"])
            cold = "warm-2"
            archive.write_bytes(b"other")
            with self.assertRaisesRegex(RuntimeError, "warm Wine prefix"):
                wine_lanes.run(archive, "test", 2, root, root / "state", spec)


class Cooperation(unittest.TestCase):
    def test_sibling_jobs_share_a_lock_until_both_finish(self):
        import fcntl
        with tempfile.NamedTemporaryFile() as other:
            runner = jobs.HeavyJobs(other.name)
            with runner.hold():
                with runner.hold():
                    self.assertEqual(runner.users, 2)
                with self.assertRaises(BlockingIOError):
                    fcntl.flock(other, fcntl.LOCK_EX | fcntl.LOCK_NB)
            fcntl.flock(other, fcntl.LOCK_EX | fcntl.LOCK_NB)

    def test_the_runner_keeps_its_place_in_the_queue(self):
        import fcntl
        import subprocess as sp
        import threading
        import time
        with tempfile.NamedTemporaryFile() as other:
            fcntl.flock(other, fcntl.LOCK_EX)
            turns = []

            def queue():
                with jobs.HeavyJobs(other.name).hold():
                    turns.append("runner")

            def waiting(count):
                node = f":{Path(other.name).stat().st_ino} "
                for _ in range(500):
                    lines = Path("/proc/locks").read_text().splitlines()
                    if sum("->" in line and node in line for line in lines) == count:
                        return
                    time.sleep(0.01)
                self.fail("Nobody is waiting for the lock.")

            runner = threading.Thread(target=queue)
            runner.start()
            waiting(1)
            later = sp.Popen(["flock", other.name, "sleep", "1"])
            waiting(2)
            fcntl.flock(other, fcntl.LOCK_UN)
            runner.join(timeout=0.9)
            self.assertEqual(turns, ["runner"])
            self.assertEqual(later.wait(timeout=10), 0)

    def test_a_stop_ends_the_wait_for_the_lock(self):
        import fcntl
        import threading
        with tempfile.NamedTemporaryFile() as other:
            fcntl.flock(other, fcntl.LOCK_EX)
            stop = threading.Timer(0.2, jobs.STOP.set)
            self.addCleanup(jobs.STOP.clear)
            stop.start()
            with jobs.HeavyJobs(other.name).hold():
                self.assertTrue(jobs.STOP.is_set())

    def test_webkit_uses_a_private_alias_for_var_tmp(self):
        cmd = ["python3", "scripts/browser-smoke.py", "--webkit", "--tools"]
        env = {"MELLOW_WEBKIT": "/package/webkit/mellow-webkit"}
        work = "/var/tmp/job"
        wrapped = jobs.job_command(cmd, work, env)
        self.assertEqual(wrapped[0], "bwrap")
        self.assertEqual(wrapped[wrapped.index("--bind"):wrapped.index("--")], [
            "--bind", work, "/tmp", "--setenv", "TMPDIR", "/tmp",
            "--setenv", "MELLOW_CHECK_TMP", "/tmp",
        ])
        self.assertEqual(wrapped[wrapped.index("--") + 1:], cmd)
        self.assertEqual(jobs.job_command(cmd, work, None), cmd)
        self.assertEqual(jobs.job_command(cmd, "/scratch/job", env), cmd)

    def test_explicit_helpers_take_precedence(self):
        with patch.dict(jobs.os.environ, {"MELLOW_GECKO": "dev", "PYTHONOPTIMIZE": "1"}):
            self.assertNotIn("MELLOW_GECKO", jobs.environment("here", {}))
            env = jobs.environment("here", {"MELLOW_GECKO": "candidate"})
            self.assertEqual(env["MELLOW_GECKO"], "candidate")
            self.assertNotIn("PYTHONOPTIMIZE", env)
            self.assertEqual(env["CARGO_BUILD_JOBS"], "4")


class Run(unittest.TestCase):
    def test_candidate_reuse_and_final_evidence(self):
        from types import SimpleNamespace
        with tempfile.TemporaryDirectory() as work, contextlib.redirect_stdout(io.StringIO()):
            root = Path(work)
            artifact = root / "kit.zip"
            artifact.write_bytes(b"kit")
            args = SimpleNamespace(artifact=[], results=root, final=False, lanes=2, jobs=1)
            config = json.loads(checks.CONFIG.read_text())
            config["artifacts"]["kit"] = {"path": str(artifact), "whole": True}
            config["suites"] = {"check": dict(command="verify", inputs=["scripts/release_check.py"],
                                              artifacts={"kit": ["*"]}, memory=1)}

            def verify(label):
                directory = root / label
                directory.mkdir()
                status = checks.verify(args, config, checks.expand(config), False, directory, root)
                return status, json.loads((directory / "summary.json").read_text())

            def run(command, log, *args, **kwargs):
                log.write_text("test result: ok. 1 passed;")
                return 0, 100

            with patch("release_check.execute", side_effect=run) as execute:
                self.assertEqual(verify("first")[0], 0)
                self.assertEqual(verify("second")[1]["results"][0]["run"], "reused")
                self.assertEqual(execute.call_count, 1)
                args.final = True
                next((root / "cache").glob("*.json")).write_text("broken")
                status, summary = verify("final")
                self.assertEqual(status, 0)
                self.assertEqual(summary["sha256"]["kit"], checks.sha(artifact))
                self.assertEqual(execute.call_count, 2)
                args.final = False
                self.assertEqual(verify("after-final")[1]["results"][0]["run"], "reused")
                artifact.write_bytes(b"changed")
                self.assertEqual(verify("third")[1]["results"][0]["run"], "rerun")
                self.assertEqual(execute.call_count, 3)

                def replace_package(*args, **kwargs):
                    artifact.write_bytes(b"replaced")
                    return run(*args, **kwargs)

                args.final = True
                execute.side_effect = replace_package
                status, summary = verify("replaced")
                self.assertEqual(status, 1)
                self.assertEqual(summary["results"][0]["result"], "fail")
