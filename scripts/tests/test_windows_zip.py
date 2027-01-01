import hashlib
import runpy
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
from zipfile import ZipFile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import chromium_fixture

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
        with self.assertRaisesRegex(ValueError, "standard helper"):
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

    def test_a_zip_has_only_the_patched_runtime_when_the_desktop_requires_it(self):
        ubo = windows["UBO"]
        build = ubo["CEF"]
        for name in windows["EXECUTABLES"][1:]:
            (self.root / name).write_bytes(name.encode())
        args = self.root, self.root, self.root, self.output
        work = self.root / "build"
        runtime = work / "src/out/Windows"
        helper = work / "mellowcef.dll"
        archive = self.root / "extension.zip"
        params = dict(ubo_work=work, ubo_helper=helper, ubo_extension=archive)
        desktop = self.root / "mellow-desktop.exe"
        with self.assertRaisesRegex(ValueError, "bundled-ubo"):
            windows["package"](*args, **params)
        desktop.write_bytes(chromium_fixture.DESKTOP)
        with self.assertRaisesRegex(ValueError, "Rebuild both"):
            windows["package"](*args, **params)
        desktop.write_bytes(windows["WEB"] + chromium_fixture.DESKTOP)
        for kwargs in ({}, dict(ubo_work=work), dict(trial=True, ubo_helper=helper)):
            with self.assertRaisesRegex(ValueError, "bundled-ubo"):
                windows["package"](*args, **kwargs)

        for name in ubo["runtime"](windows["RUNTIME"]) | {
            "bootstrap.exe", "locales/en-US.pak", "locales/pt-BR.pak", "old.pdb",
            "locales/pt-BR_FEMININE.pak", "locales/de_MASCULINE.pak", "locales/en-US_NEUTER.pak",
            "gen/components/resources/about_credits.html", "../../LICENSE", "../../cef/LICENSE.txt",
        }:
            path = runtime / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(b"X" * 100001 if name.endswith(".html") else b"custom")
        image = b" ".join(ubo["EXPORTS"])
        (runtime / "libcef.dll").write_bytes(image)
        helper.write_bytes(b"RunWinMain" + windows["WEB"])
        files = chromium_fixture.EXTENSION
        with ZipFile(archive, "w") as addon:
            for name, body in files.items():
                addon.writestr("uBlock0.chromium/" + name, body)
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        with (
            patch.dict(build, verify_prepared=lambda work: None, verify_windows=lambda path: None),
            patch.dict(build["EXTENSION"], sha256=digest),
            patch.dict(ubo["verify_archive"].__globals__, TREE=chromium_fixture.tree()),
        ):
            with self.assertRaisesRegex(ValueError, "Rebuild"):
                windows["package"](*args, **params)
            helper.write_bytes(helper.read_bytes() + image)
            windows["package"](*args, **params)
            with ZipFile(self.output) as package:
                self.assertFalse([n for n in package.namelist() if n.startswith("cef/")])
                self.assertEqual(package.read("cef-ubo/libcef.dll"), image)
                self.assertIn("cef-ubo/snapshot_blob.bin", package.namelist())
                self.assertIn("cef-ubo/locales/pt-BR_FEMININE.pak", package.namelist())
                self.assertNotIn("cef-ubo/old.pdb", package.namelist())
                self.assertNotIn("cef-ubo/v8_context_snapshot.bin", package.namelist())
                for name, body in files.items():
                    self.assertEqual(package.read(ubo["ADDON"] + name), body)
            # The trial and a release channel get the same runtime.
            windows["package"](*args, trial=True, **params)
            with ZipFile(self.output) as package:
                self.assertIn("cef-ubo/mellowcef.exe", package.namelist())
            previous = self.output.read_bytes()
            (runtime / "libcef.dll").write_bytes(b"stock")
            with self.assertRaisesRegex(ValueError, "patched"):
                windows["package"](*args, **params)
            archive.write_bytes(b"tampered")
            with self.assertRaisesRegex(ValueError, "SHA-256"):
                windows["package"](*args, **params)
            self.assertEqual(self.output.read_bytes(), previous)

        with ZipFile(self.output, "a") as package:
            package.writestr(ubo["ADDON"] + "extra.js", b"unexpected")
        with ZipFile(self.output) as package:
            with self.assertRaisesRegex(ValueError, "pinned Chromium"):
                ubo["verify_archive"](package, desktop.read_bytes(), windows["RUNTIME"], windows["WEB"])
        desktop.write_bytes(windows["WEB"] + chromium_fixture.DESKTOP)
        with ZipFile(self.output, "a") as package:
            package.writestr("CEF/mellowcef.exe", b"stock")
        with ZipFile(self.output) as package:
            with self.assertRaisesRegex(ValueError, "two Chromium"):
                ubo["verify_archive"](package, desktop.read_bytes(), windows["RUNTIME"], windows["WEB"])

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
