import hashlib
import re
import runpy
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
from zipfile import ZipFile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import cef_fixture

windows = runpy.run_path(str(Path(__file__).resolve().parents[1] / "windows-zip.py"))


class WindowsZip(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        files, pins = cef_fixture.windows(windows)
        for name, body in files.items():
            file = self.root / name.removeprefix("cef/")
            file.parent.mkdir(exist_ok=True)
            file.write_bytes(body)
        for name in ("peer-1.mellow.json", "relay.sqlite"):
            (self.root / name).write_bytes(b"private")
        (self.root / "mellow-desktop.exe").write_bytes(windows["WEB"])
        self.enterContext(patch.dict(windows["CHROMIUM"], pins))
        self.output = self.root / "app.zip"

    def package(self, **options):
        windows["package"](self.root, self.root, self.root, self.output, **options)

    def test_rejects_mixed_cef_distributions_before_replacing_a_working_zip(self):
        self.output.write_bytes(b"previous")
        for name in ("chrome_elf.dll", "mellowcef.exe", "libcef.dll", "icudtl.dat", "locales/en-US.pak"):
            with self.subTest(name=name):
                path = self.root / name
                original = path.read_bytes()
                path.write_bytes(original + b"same version, different signature")
                with self.assertRaisesRegex(ValueError, "minimal distribution"):
                    self.package(trial=True)
                self.assertEqual(self.output.read_bytes(), b"previous")
                path.write_bytes(original)
        # One language more or less is another distribution too.
        (self.root / "locales/nl.pak").write_bytes(b"dutch")
        with self.assertRaisesRegex(ValueError, "minimal distribution"):
            self.package(trial=True)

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
                self.package(trial=True)
            file.write_bytes(original)
            self.assertFalse(self.output.exists())

    def verify(self, *, unsigned=True, **changed):
        """Check a ZIP whose cef folder differs from the packaged one."""
        files, _ = cef_fixture.windows(windows)
        files |= {"cef/" + name.replace("__", "."): body for name, body in changed.items()}
        with ZipFile(self.output, "w") as archive:
            for name, body in files.items():
                if body is not None:
                    archive.writestr(name, body)
        with ZipFile(self.output) as archive:
            windows["verify_chromium"](archive, windows["WEB"], unsigned=unsigned)

    def test_signing_may_only_change_the_programs(self):
        for unsigned in (True, False):
            self.verify(unsigned=unsigned)
            # Our own helper is newer than the runtime in every build.
            self.verify(unsigned=unsigned, mellowcef__dll=b"RunWinMain new " + windows["WEB"])
            with self.assertRaisesRegex(ValueError, "resources.pak"):
                self.verify(unsigned=unsigned, resources__pak=b"other")
        with self.assertRaisesRegex(ValueError, "libcef.dll"):
            self.verify(libcef__dll=b"signed")
        self.verify(unsigned=False, libcef__dll=b"signed")

    def test_the_folder_has_every_file_and_nothing_else(self):
        for name in ("libcef__dll", "LICENSE__txt", "mellowcef__exe"):
            with self.subTest(name), self.assertRaisesRegex(ValueError, "missing"):
                self.verify(**{name: None})
        with self.assertRaisesRegex(ValueError, "empty"):
            self.verify(mellowcef__dll=b"")
        with self.assertRaisesRegex(ValueError, "Unexpected"):
            self.verify(extra__dll=b"unexpected")

    def test_a_folder_of_an_earlier_package_is_refused(self):
        self.verify()
        with ZipFile(self.output, "a") as archive:
            archive.writestr("CEF-uBO/mellowcef.dll", b"patched")
        with ZipFile(self.output) as archive, self.assertRaisesRegex(ValueError, "two Chromium"):
            windows["verify_chromium"](archive, windows["WEB"])

    def test_trial_needs_only_the_desktop_executable_and_cef(self):
        self.package(trial=True)
        with ZipFile(self.output) as archive:
            self.assertEqual(archive.read("Mellow-Next.exe"), windows["WEB"])
            self.assertEqual(
                [
                    n
                    for n in archive.namelist()
                    if not n.startswith(("cef/", "credits/", "blocking/"))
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
        self.package()
        with ZipFile(self.output) as archive:
            self.assertIn(b"demo 2", archive.read("Demo.cmd"))
            self.assertEqual(
                {
                    n
                    for n in archive.namelist()
                    if not n.startswith(("cef/", "credits/", "blocking/"))
                },
                {*windows["EXECUTABLES"], "Demo.cmd"},
            )

    def test_ladybird_needs_the_verified_runtime_and_both_protocols(self):
        helper = self.root / "mellow-ladybird-browser.exe"
        desktop = self.root / "mellow-desktop.exe"
        for name in ("mellow-lab.exe", "mellow-relay.exe"):
            (self.root / name).write_bytes(name.encode())
        args = self.root, self.root, self.root, self.output
        with self.assertRaisesRegex(ValueError, "personal Windows"):
            windows["package"](*args, trial=True, ladybird=self.root)
        modes = windows["WEB"] + b"-ladybird-session-2 " + windows["WEB"] + b"-ladybird-view-2"
        helper.write_bytes(modes)
        with self.assertRaisesRegex(ValueError, "Rebuild"):
            windows["package"](*args, ladybird=self.root)
        desktop.write_bytes(windows["WEB"] + helper.read_bytes())
        helper.write_bytes(windows["WEB"] + b"-ladybird-view-2")
        with self.assertRaisesRegex(ValueError, "Rebuild"):
            windows["package"](*args, ladybird=self.root)
        helper.write_bytes(modes)
        with self.assertRaisesRegex(ValueError, "Missing"):
            windows["package"](*args, ladybird=self.root)
        (self.root / "bin").mkdir()
        (self.root / "bin" / "ladybird-driver.exe").write_bytes(b"driver")
        runtime = self.root / "bin" / "ladybird.exe"
        runtime.write_bytes(b"pinned")
        manifest = {"bin/ladybird.exe": hashlib.sha256(b"pinned").hexdigest()}
        with patch.dict(windows["LADYBIRD"]["RUNTIME"], manifest, clear=True):
            windows["package"](*args, ladybird=self.root)
            with ZipFile(self.output) as archive:
                windows["verify_ladybird_archive"](archive, desktop.read_bytes())
                self.assertNotIn("Try-Ladybird.cmd", archive.namelist())
                self.assertNotIn("ladybird/bin/ladybird-driver.exe", archive.namelist())
                self.assertEqual(archive.read("ladybird/bin/ladybird.exe"), b"pinned")
                self.assertEqual(archive.read(helper.name), helper.read_bytes())
            runtime.write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "doesn’t match"):
                windows["package"](*args, ladybird=self.root)
