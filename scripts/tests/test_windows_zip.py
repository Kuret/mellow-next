import hashlib
import runpy
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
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
        expected = {
            name: hashlib.sha256((self.root / name).read_bytes()).hexdigest()
            for name in windows["MINIMAL"]
        }
        hashes = patch.dict(windows["MINIMAL"], expected)
        hashes.start()
        self.addCleanup(hashes.stop)
        self.output = self.root / "app.zip"

    def test_rejects_mixed_cef_distributions_before_replacing_a_working_zip(self):
        expected = {
            name for name in windows["RUNTIME"]
            if name.endswith((".dll", ".exe")) and name != "mellowcef.dll"
        }
        self.assertEqual(set(windows["MINIMAL"]), expected)
        self.output.write_bytes(b"previous")
        for name in ("chrome_elf.dll", "mellowcef.exe", "libcef.dll"):
            with self.subTest(name=name):
                path = self.root / name
                original = path.read_bytes()
                path.write_bytes(original + b"same version, different signature")
                with self.assertRaisesRegex(ValueError, "minimal distribution"):
                    windows["package"](
                        self.root, self.root, self.root, self.output, trial=True
                    )
                self.assertEqual(self.output.read_bytes(), b"previous")
                path.write_bytes(original)

    def test_cross_build_needs_the_compiled_shaders_in_its_executable(self):
        binary = self.root / "mellow-desktop.exe"
        with binary.open("ab") as output:
            for name in windows["SHADERS"]:
                data = b"DXBC" + name.encode()
                (self.root / name).write_bytes(data)
                output.write(data)
        windows["verify_shaders"](binary, self.root)
        for invalid in [b"", b"DXBCunrelated"]:
            (self.root / "path_tile_ps.cso").write_bytes(invalid)
            with self.assertRaisesRegex(ValueError, "path_tile_ps"):
                windows["verify_shaders"](binary, self.root)

    def test_rejects_stale_lab_binaries(self):
        for name in ("mellowcef.dll", "mellow-desktop.exe"):
            file = self.root / name
            original = file.read_bytes()
            file.write_bytes(b"RunWinMain")
            with self.assertRaisesRegex(ValueError, "Rebuild"):
                windows["package"](
                    self.root, self.root, self.root, self.output, trial=True
                )
            file.write_bytes(original)
            self.assertFalse(self.output.exists())

    def test_a_blocker_build_cannot_replace_the_standard_dll(self):
        helper = self.root / "mellowcef.dll"
        helper.write_bytes(helper.read_bytes() + b"cef_mellow_blocker_status_v2\0")
        with self.assertRaisesRegex(ValueError, "standard CEF"):
            windows["package"](self.root, self.root, self.root, self.output, trial=True)
        self.assertFalse(self.output.exists())

    def test_trial_needs_only_the_desktop_executable_and_cef(self):
        windows["package"](self.root, self.root, self.root, self.output, trial=True)
        with ZipFile(self.output) as archive:
            self.assertEqual(archive.read("Mellow-Next.exe"), windows["WEB"])
            self.assertEqual(
                [
                    n
                    for n in archive.namelist()
                    if not n.startswith(("cef/", "credits/"))
                ],
                ["Mellow-Next.exe"],
            )
            self.assertIn("cef/mellowcef.exe", archive.namelist())
            credits = {n for n in archive.namelist() if n.startswith("credits/")}
            self.assertEqual(
                credits,
                {
                    f"credits/{name}"
                    for name in (
                        "NOTICE.txt",
                        "MPL-2.0.txt",
                        "easylist.txt.gz",
                        "easyprivacy.txt.gz",
                        "lucide-license.txt",
                        "gpui-windows.txt",
                        "adaway.txt",
                    )
                },
            )

    def test_demo_keeps_its_launcher_but_excludes_test_profiles(self):
        for name in ("mellow-lab.exe", "mellow-relay.exe", "mellow-ladybird-browser.exe"):
            (self.root / name).write_bytes(name.encode())
        windows["package"](self.root, self.root, self.root, self.output)
        with ZipFile(self.output) as archive:
            self.assertIn(b"demo 2", archive.read("Demo.cmd"))
            self.assertEqual(
                {
                    n
                    for n in archive.namelist()
                    if not n.startswith(("cef/", "credits/"))
                },
                {*windows["EXECUTABLES"], "Demo.cmd"},
            )

    def test_ladybird_preview_needs_both_programs_but_leaves_the_driver_out(self):
        helper = self.root / "mellow-ladybird-browser.exe"
        desktop = self.root / "mellow-desktop.exe"
        for name in ("mellow-lab.exe", "mellow-relay.exe", "ladybird-driver.exe"):
            (self.root / name).write_bytes(name.encode())
        args = self.root, self.root, self.root, self.output
        with self.assertRaisesRegex(ValueError, "personal Windows"):
            windows["package"](*args, trial=True, ladybird=True)
        helper.write_bytes(b"ladybird-browser-1")
        with self.assertRaisesRegex(ValueError, "Rebuild"):
            windows["package"](*args, ladybird=True)
        desktop.write_bytes(windows["WEB"] + b"MELLOW_LADYBIRD_BROWSER ladybird-browser-1")
        helper.write_bytes(b"other")
        with self.assertRaisesRegex(ValueError, "Rebuild"):
            windows["package"](*args, ladybird=True)
        helper.write_bytes(b"ladybird-browser-1")
        windows["package"](*args, ladybird=True)
        with ZipFile(self.output) as archive:
            self.assertNotIn("ladybird-driver.exe", archive.namelist())
            self.assertEqual(archive.read(helper.name), helper.read_bytes())
            launcher = archive.read("Try-Ladybird.cmd")
            self.assertIn(b'set "MELLOW_LADYBIRD_DRIVER=%~f1"\r\n', launcher)
            self.assertIn(b'set "MELLOW_LADYBIRD_BROWSER=%~dp0mellow-ladybird-browser.exe"', launcher)
            self.assertIn(b'start "" "%~dp0mellow-desktop.exe"', launcher)
            self.assertNotIn(b"\n", launcher.replace(b"\r\n", b""))
