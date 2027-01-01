import io
import runpy
import subprocess
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import cef_fixture

SCRIPT = Path(__file__).resolve().parents[1] / "release_linux.py"
PACKAGE = runpy.run_path(str(SCRIPT))


class LinuxPackage(unittest.TestCase):
    def examine(self, files):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "package.tar.gz"
            with tarfile.open(path, "w:gz") as archive:
                for name, body in files.items():
                    item = tarfile.TarInfo("Mellow-Next/" + name)
                    item.size = len(body)
                    archive.addfile(item, io.BytesIO(body))
            return subprocess.run(
                [sys.executable, SCRIPT, path], capture_output=True, text=True, check=False
            )

    def test_a_whole_build_passes(self):
        done = self.examine(cef_fixture.linux(PACKAGE))
        self.assertEqual((done.returncode, done.stderr), (0, ""))

    def test_a_part_of_an_earlier_build_stops_the_package(self):
        whole = cef_fixture.linux(PACKAGE)
        for name in PACKAGE["PARTS"]:
            name = name.removeprefix("Mellow-Next/")
            with self.subTest(name):
                done = self.examine(whole | {name: b"earlier build"})
                self.assertEqual(done.returncode, 1)
                self.assertIn(name, done.stderr)

    def test_an_incomplete_chromium_stops_the_package(self):
        whole = cef_fixture.linux(PACKAGE)
        for skipped in whole:
            with self.subTest(skipped):
                done = self.examine({n: body for n, body in whole.items() if n != skipped})
                self.assertEqual(done.returncode, 1)
                self.assertIn(skipped, done.stderr)

    def test_the_chromium_folder_of_an_earlier_package_is_refused(self):
        done = self.examine(cef_fixture.linux(PACKAGE) | {"cef-ubo/mellowcef": b"patched"})
        self.assertIn("two Chromium", done.stderr)

    def test_a_text_can_lie_across_two_blocks(self):
        version = PACKAGE["CEF"]
        files = cef_fixture.linux(PACKAGE)
        files["cef/libcef.so"] = b"x" * (1024 * 1024 - 5) + version
        self.assertEqual(self.examine(files).returncode, 0)


if __name__ == "__main__":
    unittest.main()
