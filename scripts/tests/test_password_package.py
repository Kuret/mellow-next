"""Synthetic executables only. A package check must never launch a helper."""

import io
import json
import os
import runpy
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
from zipfile import ZipFile

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(SCRIPTS), str(SCRIPTS / "tests")]
import cef_fixture
import engine_updates
import password_package as passwords
import release_linux


class LocalPackages(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.enterContext(patch.dict(os.environ, {"MELLOW_WITH_PASSWORDS": "1"}, clear=True))
        self.pin = json.loads((SCRIPTS / "engine_updates.json").read_text())["passwords"]
        self.enterContext(patch.object(engine_updates, "password_pins", return_value=self.pin))
        self.notice = f"Go {self.pin['go']}\n{engine_updates.PASSWORD_SDK} {self.pin['sdk']}\n".encode()
        source = self.root / "source"
        source.mkdir()
        (source / "NOTICES.txt").write_bytes(self.notice)
        self.enterContext(patch.object(passwords, "SOURCE", source))
        self.enterContext(patch.object(passwords.subprocess, "run", side_effect=self.build))
        self.enterContext(patch.object(passwords.subprocess, "check_output", side_effect=self.inspect))
        self.protocol = b"MellowNext-Passwords-v1"
        self.marker = b"mellow-passwords 1 " + self.protocol + b" onepassword-sdk-go " + self.pin["sdk"].encode()
        self.built = []

    def build(self, args, **kwargs):
        script, system, arch, path = args
        self.assertEqual(script, passwords.SOURCE / "build.sh")
        self.assertTrue(path.is_absolute())
        self.built.append((system, arch))
        path.write_bytes(self.marker)
        path.chmod(0o700)

    def metadata(self, system, arch):
        settings = {"GOOS": system, "GOARCH": arch, "CGO_ENABLED": "0" if system == "windows" else "1",
                    "-tags": "desktop", "-trimpath": "true"}
        return {
            "GoVersion": self.pin["go"], "Path": "mellow/passwords",
            "Deps": [{"Path": engine_updates.PASSWORD_SDK, "Version": self.pin["sdk"],
                      "Sum": self.pin["checksum"]}],
            "Settings": [{"Key": key, "Value": value} for key, value in settings.items()],
        }

    def inspect(self, args, **kwargs):
        self.assertEqual(args[:-1], ["go", "version", "-m", "-json"])
        self.assertTrue(args[-1].is_file())
        return json.dumps(self.metadata(*self.built[-1]))

    def test_owner_downloads_have_only_the_checked_helper_and_its_notice(self):
        for system in ("linux", "windows"):
            passwords.personal_connector(self.root, system, self.protocol)
        with ZipFile(self.root / passwords.CONNECTORS["windows"]) as archive:
            self.assertEqual(archive.namelist(), ["mellow-passwords.exe", passwords.NOTICE])
            passwords.check_zip(archive, self.protocol)
        with tarfile.open(self.root / passwords.CONNECTORS["linux"]) as archive:
            self.assertEqual(archive.getnames(), ["mellow-passwords", passwords.NOTICE])
            self.assertTrue(archive.getmember("mellow-passwords").mode & 0o100)
            self.assertEqual(archive.extractfile("mellow-passwords").read(), self.marker)
            self.assertEqual(archive.extractfile(passwords.NOTICE).read(), self.notice)

    def test_private_connectors_are_opt_in_and_never_part_of_a_release(self):
        os.environ.clear()
        for system, name in passwords.CONNECTORS.items():
            passwords.personal_connector(self.root, system, self.protocol)
            self.assertFalse((self.root / name).exists())
        os.environ.update(MELLOW_WITH_PASSWORDS="1", MELLOW_RELEASE_CHANNEL="preview")
        with self.assertRaises(ValueError):
            passwords.personal_connector(self.root, "windows", self.protocol)
        self.assertFalse(self.built)

    def test_native_layout_and_go_target(self):
        for system in ("linux", "darwin"):
            for arch in ("amd64", "arm64"):
                root = self.root / system / arch
                folder = root / "MacOS" if system == "darwin" else root
                folder.mkdir(parents=True)
                credits = root / ("Resources/Credits" if system == "darwin" else "credits")
                (folder / "mellow-desktop").write_bytes(self.protocol)
                passwords.stage(root, system, arch)
                self.assertEqual(self.built[-1], (system, arch))
                self.assertEqual((folder / "mellow-passwords").read_bytes(), self.marker)
                self.assertEqual((credits / "1password.txt").read_bytes(), self.notice)

    def test_missing_helper_needs_no_go_or_sdk(self):
        os.environ.clear()
        self.assertFalse(passwords.enabled())
        passwords.Archive("linux").check(b"old desktop")
        engine_updates.password_pins.assert_not_called()
        self.assertFalse(self.built)

    def test_never_package_for_trial_or_release(self):
        with self.assertRaises(ValueError):
            passwords.enabled(trial=True)
        for key in ("MELLOW_RELEASE_CHANNEL", "MELLOW_RELEASE_ROOT", "MELLOW_TRIAL"):
            with patch.dict(os.environ, {key: "x"}), self.assertRaises(ValueError):
                passwords.enabled()
        self.assertFalse(self.built)

    def test_static_inspection_rejects_replaced_fake_stale_or_incompatible_helpers(self):
        path = self.root / "mellow-passwords"
        path.write_bytes(self.marker)
        path.chmod(0o700)
        for change in ("GoVersion", "Path", "GOOS", "GOARCH", "CGO_ENABLED", "-tags",
                       "Sum", "Version", "Replace"):
            info = self.metadata("linux", "amd64")
            if change in ("GoVersion", "Path"):
                info[change] = "other"
            elif change in ("Version", "Sum", "Replace"):
                info["Deps"][0][change] = "other"
            else:
                next(item for item in info["Settings"] if item["Key"] == change)["Value"] = "fake"
            with self.subTest(change), patch.object(passwords.subprocess, "check_output",
                                                    return_value=json.dumps(info)), self.assertRaises(ValueError):
                passwords.verify(path, self.notice, self.protocol, "linux", "amd64")
        self.built.append(("linux", "amd64"))
        for binary, notice, desktop in (
            (b"old", self.notice, self.protocol), (self.marker, b"wrong", self.protocol),
            (self.marker, self.notice, b"old"), (self.marker, self.notice, self.protocol + b"MellowRelease/v1/stable/"),
        ):
            path.write_bytes(binary)
            with self.assertRaises(ValueError):
                passwords.verify(path, notice, desktop, "linux", "amd64")

    def test_budget_includes_the_notice(self):
        path = self.root / "mellow-passwords"
        path.write_bytes(self.marker)
        self.built.append(("linux", "amd64"))
        with patch.object(passwords, "LIMIT", len(passwords.zlib.compress(self.marker, 4))):
            with self.assertRaisesRegex(ValueError, "budget"):
                passwords.verify(path, self.notice, self.protocol, "linux", "amd64")

    def test_windows_zip_includes_exactly_the_built_helper_and_notices(self):
        package = runpy.run_path(str(SCRIPTS / "windows-zip.py"))
        files, pins = cef_fixture.windows(package)
        for name, body in files.items():
            path = self.root / name.removeprefix("cef/")
            path.parent.mkdir(exist_ok=True)
            path.write_bytes(body)
        for name in package["EXECUTABLES"]:
            (self.root / name).write_bytes(package["WEB"] + self.protocol)
        (self.root / "mellow-passwords.exe").write_bytes(b"old")
        output = self.root / "windows.zip"
        with patch.dict(package["CHROMIUM"], pins):
            package["package"](self.root, self.root, self.root, output)
        with ZipFile(output) as archive:
            self.assertEqual(archive.read("mellow-passwords.exe"), self.marker)
            self.assertEqual(archive.read("credits/1password.txt"), self.notice)
        self.assertEqual(self.built, [("windows", "amd64")])

    def test_linux_archive_requires_executable_and_matching_notices(self):
        self.built.append(("linux", "amd64"))
        path = self.root / "linux.tar.gz"
        files = cef_fixture.linux(vars(release_linux))
        files["mellow-desktop"] += self.protocol
        for mode, notice in ((0o700, self.notice), (0o600, self.notice), (0o700, None), (0o700, b"stale")):
            contents = files | {"mellow-passwords": self.marker}
            if notice:
                contents["credits/1password.txt"] = notice
            with tarfile.open(path, "w:gz") as archive:
                for name, body in contents.items():
                    item = tarfile.TarInfo("Mellow-Next/" + name)
                    item.size = len(body)
                    item.mode = mode
                    archive.addfile(item, io.BytesIO(body))
            if mode == 0o700 and notice == self.notice:
                release_linux.main(path)
            else:
                with self.assertRaises(ValueError):
                    release_linux.main(path)

    def test_partial_or_misplaced_archives_are_never_optional(self):
        for names in (["nested/mellow-passwords.exe"], ["credits/1password.txt"],
                      ["mellow-passwords.exe"], ["mellow-passwords.exe"] * 2, ["MELLOW-PASSWORDS.exe"]):
            with self.subTest(names=names), self.assertRaises(ValueError):
                archive = passwords.Archive("windows")
                for name in names:
                    archive.read(name, io.BytesIO(b"body"))
                archive.check(self.protocol)
