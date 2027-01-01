import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parents[1]


class LinuxLauncher(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory(prefix="Mellow Next ")
        self.addCleanup(directory.cleanup)
        self.app = Path(directory.name).resolve()
        self.launch = self.app / "Mellow-Next"
        shutil.copy(SCRIPTS / "linux-launch.sh", self.launch)
        self.desktop = self.app / "mellow-desktop"
        self.desktop.write_text(
            '#!/bin/sh\nprintf "%s\\n" "$MELLOW_CEF$MELLOW_CEF_OSR$MELLOW_CEF_UBO" "$@"\n'
        )
        self.desktop.chmod(0o700)

    def invoke(self, *args, **inherited):
        return subprocess.run(
            [self.launch, *args],
            env={"PATH": os.environ["PATH"], **inherited},
            cwd=self.app.parent,
            capture_output=True,
            check=False,
            text=True,
            timeout=5,
        )

    def test_desktop_entries_only_open_the_app_or_offer_one_preview_address(self):
        menu = self.invoke("--desktop-link")
        menu.check_returncode()
        self.assertEqual(menu.stdout, "\n")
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
            self.assertEqual(link.stdout.splitlines()[1:], ["--preview", url])
        extra = self.invoke("--desktop-link", "--profile", "other")
        self.assertNotEqual(extra.returncode, 0)
        self.assertEqual(extra.stdout, "")

    def test_the_desktop_picks_the_only_runtime_with_or_without_the_former_option(self):
        args = ["--data", "my test folder"]
        for flags in ([], ["--chromium-ubo"], ["--chromium-ubo", "--chromium-ubo"]):
            # No runtime in this folder. The launcher must not choose another
            # one or hide the error from the browser window.
            result = self.invoke(*flags, *args)
            result.check_returncode()
            self.assertEqual(result.stdout.splitlines(), ["", *args])

    def test_a_helper_from_the_terminal_of_an_earlier_version_is_ignored(self):
        # That version exported its own Chromium to everything it started.
        old = {"MELLOW_CEF_OSR": "/old/cef/mellowcef", "MELLOW_CEF_UBO": "/old/cef-ubo/mellowcef"}
        result = self.invoke("--data", "folder", **old)
        result.check_returncode()
        self.assertEqual(result.stdout.splitlines(), ["", "--data", "folder"])

    def test_webkit_is_optional_and_combines_with_the_former_chromium_option(self):
        helper = self.app / "webkit/mellow-webkit"
        helper.parent.mkdir()
        helper.write_text('#!/bin/sh\n[ "$1" = --version ]\n')
        helper.chmod(0o700)
        self.desktop.write_text('#!/bin/sh\nprintf "%s\\n" "$MELLOW_WEBKIT" "$@"\n')
        self.assertEqual(
            self.invoke("--data", "--webkit").stdout.splitlines(), ["", "--data", "--webkit"]
        )
        for flags in (("--webkit", "--chromium-ubo"), ("--chromium-ubo", "--webkit")):
            result = self.invoke(*flags, "--data", "my test folder")
            result.check_returncode()
            self.assertEqual(
                result.stdout.splitlines(), [str(helper), "--data", "my test folder"]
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
