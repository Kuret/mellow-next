import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parents[1]


class LinuxBlocker(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory(prefix="Mellow Next ")
        self.addCleanup(directory.cleanup)
        self.app = Path(directory.name).resolve()
        self.launch = self.app / "Mellow-Next"
        shutil.copy(SCRIPTS / "linux-launch.sh", self.launch)
        self.desktop = self.app / "mellow-desktop"
        self.desktop.write_text(
            '#!/bin/sh\nprintf "%s\\n" "$MELLOW_CEF_OSR" "$MELLOW_CEF_UBO" "$@"\n'
        )
        self.desktop.chmod(0o700)

    def invoke(self, *args):
        return subprocess.run(
            [self.launch, *args],
            env={"PATH": os.environ["PATH"]},
            cwd=self.app.parent,
            capture_output=True,
            check=False,
            text=True,
            timeout=5,
        )

    def test_desktop_entries_only_open_the_app_or_offer_one_preview_address(self):
        menu = self.invoke("--desktop-link")
        menu.check_returncode()
        self.assertEqual(len(menu.stdout.splitlines()), 2)
        for url in (
            "https://example.test/a%20x?x=3&y=%2B#here",
            "--lab",
            "--chromium-ubo",
            "--import-zen",
            "demo",
            "a file",
        ):
            link = self.invoke("--desktop-link", url)
            link.check_returncode()
            self.assertEqual(link.stdout.splitlines()[2:], ["--preview", url])
        extra = self.invoke("--desktop-link", "--profile", "other")
        self.assertNotEqual(extra.returncode, 0)
        self.assertEqual(extra.stdout, "")

    def test_only_opt_in_uses_the_second_helper(self):
        helper = self.app / "cef-ubo/mellowcef"
        helper.parent.mkdir()
        helper.touch(mode=0o700)
        manifest = helper.parent / "mellow-ublock/manifest.json"
        manifest.parent.mkdir()
        manifest.touch()
        stock = str(self.app / "cef/mellowcef")
        args = ["--data", "my test folder"]
        plain = self.invoke(*args)
        plain.check_returncode()
        self.assertEqual(plain.stdout.splitlines(), [stock, "", *args])
        opted_in = self.invoke("--chromium-ubo", *args)
        opted_in.check_returncode()
        self.assertEqual(opted_in.stdout.splitlines(), [stock, str(helper), *args])

    def test_missing_blocker_cannot_open_an_ordinary_page_instead(self):
        result = self.invoke("--chromium-ubo", "https://example.test/")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")
        self.assertIn("uBlock Origin", result.stderr)

    def test_webkit_is_optional_and_combines_with_the_chromium_experiment(self):
        helper = self.app / "webkit/mellow-webkit"
        helper.parent.mkdir()
        helper.write_text('#!/bin/sh\n[ "$1" = --version ]\n')
        helper.chmod(0o700)
        chromium = self.app / "cef-ubo/mellowcef"
        chromium.parent.mkdir()
        chromium.touch(mode=0o700)
        manifest = chromium.parent / "mellow-ublock/manifest.json"
        manifest.parent.mkdir()
        manifest.touch()
        self.desktop.write_text(
            '#!/bin/sh\nprintf "%s\\n" "$MELLOW_WEBKIT" "$MELLOW_CEF_UBO" "$@"\n'
        )
        self.assertEqual(
            self.invoke("--data", "--webkit").stdout.splitlines(),
            ["", "", "--data", "--webkit"],
        )
        for flags in (("--webkit", "--chromium-ubo"), ("--chromium-ubo", "--webkit")):
            result = self.invoke(*flags, "--data", "my test folder")
            result.check_returncode()
            self.assertEqual(
                result.stdout.splitlines(),
                [str(helper), str(chromium), "--data", "my test folder"],
            )

    def test_webkit_does_not_silently_substitute_an_engine(self):
        missing = self.invoke("--webkit", "https://example.test/")
        self.assertNotEqual(missing.returncode, 0)
        self.assertEqual(missing.stdout, "")
        self.assertIn("WebKit helper", missing.stderr)
        helper = self.app / "webkit/mellow-webkit"
        helper.parent.mkdir()
        helper.write_text("#!/bin/sh\nexit 1\n")
        helper.chmod(0o700)
        incompatible = self.invoke("--webkit", "https://example.test/")
        self.assertNotEqual(incompatible.returncode, 0)
        self.assertEqual(incompatible.stdout, "")
        self.assertIn("WebKitGTK", incompatible.stderr)
