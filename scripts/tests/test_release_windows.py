import io
import stat
import subprocess
import sys
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import release_windows as release

REPORT = """Signature Index: 0  (Primary Signature)
Message digest algorithm  : SHA256
Message digest algorithm: SHA256
    Hash Algorithm: sha256
Leaf hash match: ok
Timestamp Server Signature verification: ok
Signature verification: ok
Number of verified signatures: 1
Succeeded
"""


class ReleaseWindows(unittest.TestCase):
    def examine(self, *, extra=(), skip="", link="", demo=release.PACKAGE["DEMO"]):
        data = io.BytesIO()
        with zipfile.ZipFile(data, "w") as archive:
            for name in sorted(release.EXPECTED - {skip, "Demo.cmd"}) + list(extra):
                entry = zipfile.ZipInfo(name)
                if name == link:
                    entry.external_attr = (stat.S_IFLNK | 0o777) << 16
                archive.writestr(entry, b"file")
            archive.writestr("Demo.cmd", demo)
        with zipfile.ZipFile(data) as archive:
            release.check_entries(archive)

    def test_only_the_expected_files_can_enter_the_signing_stage(self):
        self.examine(
            extra=[
                "cef/locales/fr.pak",
                "cef/locales/en-US_NEUTER.pak",
            ]
        )
        self.assertEqual(len(release.UPSTREAM), 40)
        self.assertEqual(
            release.PUBLISHER,
            {
                "mellow-desktop.exe",
                "mellow-relay.exe",
                "mellow-lab.exe",
                "cef/mellowcef.dll",
                "cef/mellowcef.exe",
                "cef/chrome_elf.dll",
                "cef/dxcompiler.dll",
                "cef/libcef.dll",
                "cef/vk_swiftshader.dll",
                "cef/vulkan-1.dll",
            },
        )
        for name in (
            "gecko/extra.exe",
            "cef-ubo/mellowcef.dll",
            "cef/mellow-ublock/manifest.json",
            "cef/MELLOWCEF.DLL",
            "cef/mellowcef.dll:stream",
            "cef/./libcef.dll",
            "cef/libcef.dll ",
            r"cef\libcef.dll",
            "tools/setup.cmd",
            "cef/locales/con.pak",
            "cef/locales/en-us.pak",
            "cef/locales/../evil.pak",
        ):
            with self.subTest(name=name), self.assertRaises(ValueError):
                self.examine(extra=[name])
        with self.assertRaises(ValueError):
            self.examine(skip="cef/mellowcef.exe")
        with self.assertRaises(ValueError):
            self.examine(link="gecko/firefox.exe")
        with self.assertRaises(ValueError):
            self.examine(demo=b"other")

    def test_signed_vendor_programs_are_never_replaced(self):
        with (
            patch.object(release.release_gecko, "check_zip"),
            zipfile.ZipFile(io.BytesIO(), "w") as archive,
        ):
            archive.writestr("cef/d3dcompiler_47.dll", b"changed")
            with self.assertRaisesRegex(ValueError, "d3dcompiler_47.dll"):
                release.check_vendor(archive)

    def test_signing_keys_and_trust_store_are_required(self):
        for cert, roots in ((None, Path("roots")), ("aa" * 32, None)):
            with self.assertRaisesRegex(ValueError, "windows-cert-sha256"):
                release.check_stable("preview.zip", 42, cert, roots, b"root")

    def test_verifier_must_confirm_one_pinned_timestamped_primary_signature(self):
        def check(report, status=0):
            done = subprocess.CompletedProcess([], status, stdout=report)
            with patch.object(subprocess, "run", return_value=done) as run:
                release.verify_signature(
                    Path("browser.exe"), ":".join(["AB"] * 32), Path("roots.pem")
                )
                args = run.call_args.args[0]
                self.assertIn("-require-leaf-hash", args)
                self.assertIn("sha256:" + "ab" * 32, args)
                self.assertEqual(args.count(Path("roots.pem")), 2)
                self.assertFalse(any(str(arg).startswith("-ignore") for arg in args))

        check(REPORT)
        with self.assertRaises(ValueError):
            check(REPORT, 1)
        for report in (
            "",
            REPORT.replace(" ok", " error"),
            REPORT.replace("sha256", "sha1"),
            REPORT.replace("SHA256", "SHA1"),
            REPORT.replace("Leaf hash match: ok", ""),
            REPORT.replace("Timestamp Server Signature verification: ok", ""),
            REPORT.replace("verified signatures: 1", "verified signatures: 2"),
            REPORT + "Signature Index: 1 (Nested Signature)\n",
        ):
            with self.subTest(report=report), self.assertRaises(ValueError):
                check(report)
