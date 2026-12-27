import runpy
import tempfile
import unittest
from pathlib import Path
from zipfile import ZipFile

windows = runpy.run_path(str(Path(__file__).resolve().parents[1] / "windows-zip.py"))


class WindowsZip(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        for name in (
            "mellow-desktop.exe",
            "peer-1.mellow.json",
            "relay.sqlite",
            "LICENSE.txt",
            "CREDITS.html",
            "locales/en-US.pak",
            *windows["RUNTIME"],
        ):
            file = self.root / name
            file.parent.mkdir(exist_ok=True)
            file.write_bytes(name.encode())
        (self.root / "mellowcef.exe").write_bytes(b"289b33a8be8a12a3")
        (self.root / "mellowcef.dll").write_bytes(b"RunWinMain" + windows["WEB"])
        (self.root / "mellow-desktop.exe").write_bytes(windows["WEB"])
        self.output = self.root / "app.zip"

    def test_rejects_stale_lab_binaries(self):
        for name in ("mellowcef.dll", "mellow-desktop.exe"):
            file = self.root / name
            original = file.read_bytes()
            file.write_bytes(b"RunWinMain")
            with self.assertRaisesRegex(ValueError, "Rebuild"):
                windows["package"](self.root, self.root, self.root, self.output, trial=True)
            file.write_bytes(original)
            self.assertFalse(self.output.exists())

    def test_trial_needs_only_the_desktop_executable_and_cef(self):
        windows["package"](self.root, self.root, self.root, self.output, trial=True)
        with ZipFile(self.output) as archive:
            self.assertEqual(archive.read("Mellow-Next.exe"), windows["WEB"])
            self.assertEqual(
                [n for n in archive.namelist() if not n.startswith("cef/")], ["Mellow-Next.exe"]
            )
            self.assertIn("cef/mellowcef.exe", archive.namelist())

    def test_demo_keeps_its_launcher_but_excludes_test_profiles(self):
        for name in ("mellow-lab.exe", "mellow-relay.exe"):
            (self.root / name).write_bytes(name.encode())
        windows["package"](self.root, self.root, self.root, self.output)
        with ZipFile(self.output) as archive:
            self.assertIn(b"demo 2", archive.read("Demo.cmd"))
            self.assertEqual(
                {n for n in archive.namelist() if not n.startswith("cef/")},
                {*windows["EXECUTABLES"], "Demo.cmd"},
            )
