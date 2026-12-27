"""Check the Gecko packaging boundary without downloading a browser."""

import json
import runpy
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[2]
build = runpy.run_path(str(ROOT / "helpers/gecko/build.py"))
windows = runpy.run_path(str(ROOT / "scripts/windows-zip.py"))


class GeckoPackage(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.stage = Path(work.name)
        for platform in ["linux", "windows"]:
            names = (ROOT / f"helpers/gecko/{platform}.files").read_text().splitlines()
            for name in names:
                file = self.stage / name
                file.parent.mkdir(exist_ok=True, parents=True)
                file.write_bytes(name.encode())
        self.unknown = self.stage / "profile.mellow.json"
        self.unknown.write_bytes(b"test profile")
        self.addon = self.stage / "mellow-ubo.xpi"
        self.app = self.stage / "application.ini"
        self.app.write_text(
            f"CodeName=Mellow\nVersion={build['VERSION']}\nBuildID={build['BUILD_ID']}\n"
        )
        self.policy = self.stage / "distribution/policies.json"
        self.policy.write_text(json.dumps({"policies": build["POLICIES"]}))
        self.chrome = self.stage / "browser/omni.ja"
        with ZipFile(self.chrome, "w") as archive:
            archive.writestr(build["CONTENT"] + "browser.xhtml", build["PANE_WINDOW"])
            for name, data in build["modules"]().items():
                archive.writestr("chrome/browser/content/browser/" + name, data)
        fixture = ("fixture", build["digest"](self.addon))
        self.override = patch.dict(build["FILES"], {"ublock.xpi": fixture})
        self.override.start()
        self.addCleanup(self.override.stop)

    def test_only_the_expected_runtime_and_its_sources_are_packaged(self):
        for platform, binary in (("linux", "firefox"), ("windows", "firefox.exe")):
            files = build["package_files"](platform, self.stage)
            self.assertIn("gecko/" + binary, files)
            self.assertIn("gecko/browser/omni.ja", files)
            self.assertIn("gecko/mellow-ubo.xpi", files)
            self.assertIn("credits/gecko/NOTICE.txt", files)
            self.assertIn("credits/gecko/host.js", files)
            self.assertNotIn(self.unknown, files.values())
            self.assertNotIn("gecko/updater.exe", files)
            self.assertNotIn("gecko/updater", files)
            self.assertTrue(all(path.is_file() for path in files.values()))

    def test_an_outdated_chrome_module_requires_a_rebuild(self):
        modules = build["modules"]()
        modules["mellow-host.js"] = b"outdated module"
        with ZipFile(self.chrome, "w") as archive:
            for name, data in modules.items():
                archive.writestr("chrome/browser/content/browser/" + name, data)
        with self.assertRaisesRegex(ValueError, "Rebuild"):
            build["package_files"]("windows", self.stage)

    def test_require_a_window_that_can_shrink_into_a_split(self):
        with ZipFile(self.chrome, "w") as archive:
            archive.writestr(build["CONTENT"] + "browser.xhtml", build["WINDOW"])
            for name, data in build["modules"]().items():
                archive.writestr(build["CONTENT"] + name, data)
        with self.assertRaisesRegex(ValueError, "narrow panes"):
            build["package_files"]("linux", self.stage)

    def test_require_the_exact_signed_extension(self):
        self.addon.write_bytes(b"something else")
        with self.assertRaisesRegex(ValueError, "checksum"):
            build["package_files"]("windows", self.stage)

    def test_enforce_policies(self):
        self.policy.write_text("{}")
        with self.assertRaisesRegex(ValueError, "policies"):
            build["package_files"]("linux", self.stage)

    def test_refuse_runtime_symlinks(self):
        file = self.stage / "firefox.exe"
        file.unlink()
        try:
            file.symlink_to(self.unknown)
        except OSError:
            self.skipTest("Creating symlinks is unavailable on this host")
        with self.assertRaisesRegex(ValueError, "runtime file"):
            build["package_files"]("windows", self.stage)

    def test_windows_packager_refuses_stale_addons(self):
        with self.assertRaisesRegex(ValueError, "checksum"):
            windows["package"](
                self.stage,
                self.stage,
                self.stage,
                self.stage / "out.zip",
                gecko=self.stage,
            )
