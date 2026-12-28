import io
import runpy
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))
check = runpy.run_path(str(SCRIPTS / "update-repository.py"))["check_contents"]


class BrowserArchive(unittest.TestCase):
    def examine(self, additional=()):
        with tempfile.TemporaryDirectory() as tmp:
            package = Path(tmp) / "Mellow-Next-Linux-x64.tar.gz"
            with tarfile.open(package, "w:gz") as archive:
                for name in (
                    "Mellow-Next",
                    "mellow-desktop",
                    "cef/mellowcef",
                    "gecko/firefox",
                    *additional,
                ):
                    item = tarfile.TarInfo(f"Mellow-Next/{name}")
                    item.size = 1
                    archive.addfile(item, io.BytesIO(b"x"))
            check(package, "linux-x64", 1)

    def test_plain_package(self):
        self.examine()

    def test_partial_blocker(self):
        with self.assertRaises(ValueError):
            self.examine(["cef-ubo/libcef.so"])

    def test_unverified_blocker(self):
        with self.assertRaises(ValueError):
            self.examine(
                [
                    f"cef-ubo/{item}"
                    for item in (
                        "mellowcef",
                        "libcef.so",
                        "resources.pak",
                        "locales/en-US.pak",
                        "NOTICE.txt",
                        "LICENSE.txt",
                        "Chromium-LICENSE.txt",
                        "CREDITS.html",
                        "mellow-ublock/LICENSE.txt",
                        "mellow-ublock/manifest.json",
                    )
                ]
            )
