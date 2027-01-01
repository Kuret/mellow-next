import runpy
import subprocess
import sys
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))
smoke = runpy.run_path(str(SCRIPTS / "windows-smoke.py"))


class Results(unittest.TestCase):
    def check(self, output, names=(), status=0):
        done = subprocess.CompletedProcess([], status, stdout=output.encode())
        smoke["check_results"](done, list(names))

    def test_a_run_without_the_asked_tests_is_a_failure(self):
        one = "test ubo::logger ... ok\n"
        # A test can print between its name and its result.
        two = "test ubo::memory ... preview: nothing on disk\nok\n"
        both = one + two + "\ntest result: ok. 2 passed; 0 failed\n"
        self.check(both)
        self.check(both, ["ubo::logger", "ubo::memory"])
        for output, names in (
            ("running 0 tests\n\ntest result: ok. 0 passed; 0 failed\n", []),
            ("", []),
            (both, ["ubo::logger", "ubo::other"]),
            (one + "test result: ok. 1 passed; 0 failed\n", ["ubo::logger", "ubo::memory"]),
        ):
            with self.subTest(output, names=names), self.assertRaises(RuntimeError):
                self.check(output, names)
        with self.assertRaises(subprocess.CalledProcessError):
            self.check(both, status=101)

    def test_every_listed_test_exists(self):
        names = (SCRIPTS / "windows-smoke.py").read_text()
        names = names.split('filters = ["chromium_ubo::" + name for name in (')[1].split(")]")[0]
        names = [part.strip().strip('"') for part in names.split(",") if part.strip()]
        self.assertGreater(len(names), 20)
        source = (SCRIPTS.parent / "crates/host/tests/web/chromium_ubo.rs").read_text()
        for name in names:
            self.assertIn(f"fn {name}()", source)

    def test_output_is_kept_and_a_hung_run_ends(self):
        run = smoke["run_tests"]
        done = run([sys.executable, "-c", "print('test result: ok. 1 passed')"], timeout=20)
        self.check(done.stdout.decode())
        with self.assertRaises(subprocess.TimeoutExpired):
            run([sys.executable, "-c", "import time; time.sleep(30)"], timeout=0.3)


if __name__ == "__main__":
    unittest.main()
