import io
import runpy
import subprocess
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import chromium_fixture

SCRIPT = Path(__file__).resolve().parents[1] / "release_linux.py"
PACKAGE = runpy.run_path(str(SCRIPT))["PACKAGE"]


class LinuxPackage(unittest.TestCase):
    def stage(self, files):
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

    def test_the_packager_accepts_either_whole_build(self):
        patched = chromium_fixture.linux(PACKAGE)
        stock = {"mellow-desktop": PACKAGE["WEB"], "cef/mellowcef": b"stock"}
        for files in (patched, stock):
            done = self.stage(files)
            self.assertEqual((done.returncode, done.stderr), (0, ""))

    def test_the_packager_stops_on_a_part_of_an_earlier_build(self):
        patched = chromium_fixture.linux(PACKAGE)
        for name in patched:
            with self.subTest(name):
                done = self.stage(patched | {name: b"earlier build"})
                self.assertEqual(done.returncode, 1)
                self.assertIn(name, done.stderr)
        # A desktop that insists on uBlock Origin next to stock CEF.
        desktop = {"mellow-desktop": patched["mellow-desktop"], "cef/mellowcef": b"stock"}
        self.assertEqual(self.stage(desktop).returncode, 1)


if __name__ == "__main__":
    unittest.main()
