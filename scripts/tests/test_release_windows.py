import io
import stat
import subprocess
import sys
import tempfile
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
                "cef-ubo/locales/fr.pak",
                "cef-ubo/locales/en-US_NEUTER.pak",
                "cef-ubo/mellow-ublock/_locales/pt_BR/messages.json",
            ]
        )
        self.assertEqual(len(release.UPSTREAM), 40)
        self.assertEqual(
            release.PUBLISHER,
            {
                "mellow-desktop.exe",
                "mellow-relay.exe",
                "mellow-lab.exe",
                "cef-ubo/mellowcef.dll",
                "cef-ubo/mellowcef.exe",
                "cef-ubo/chrome_elf.dll",
                "cef-ubo/dxcompiler.dll",
                "cef-ubo/libcef.dll",
                "cef-ubo/vk_swiftshader.dll",
                "cef-ubo/vulkan-1.dll",
                "cef-ubo/libEGL.dll",
                "cef-ubo/libGLESv2.dll",
            },
        )
        for name in (
            "gecko/extra.exe",
            "cef/mellowcef.dll",
            "cef-ubo/mellow-ublock/../evil.js",
            "cef-ubo/mellow-ublock/js/.hidden",
            "cef-ubo/MELLOWCEF.DLL",
            "cef-ubo/mellowcef.dll:stream",
            "cef-ubo/./libcef.dll",
            "cef-ubo/libcef.dll ",
            r"cef-ubo\libcef.dll",
            "tools/setup.cmd",
            "cef-ubo/locales/con.pak",
            "cef-ubo/locales/en-us.pak",
            "cef-ubo/locales/../evil.pak",
        ):
            with self.subTest(name=name), self.assertRaises(ValueError):
                self.examine(extra=[name])
        with self.assertRaises(ValueError):
            self.examine(skip="cef-ubo/mellowcef.exe")
        with self.assertRaises(ValueError):
            self.examine(link="gecko/firefox.exe")
        with self.assertRaises(ValueError):
            self.examine(demo=b"other")

    def test_only_the_runtime_that_was_tested_reaches_signing(self):
        ubo, names = release.UBO, release.PACKAGE["RUNTIME"]
        files = {name: b"tested " + name.encode() for name in release.CHROMIUM_FILES}

        def archive(**changed):
            data = io.BytesIO()
            with zipfile.ZipFile(data, "w") as output:
                for name, body in (files | changed).items():
                    output.writestr(name, body)
            return zipfile.ZipFile(data)

        pins = self.enterContext(tempfile.TemporaryDirectory())
        (Path(pins) / "scripts").mkdir()
        recorded = ubo["runtime_digests"](archive(), names)
        (Path(pins) / "scripts/windows-chromium.sha256").write_text(
            "".join(f"{digest} {name}\n" for name, digest in recorded.items())
        )
        # The real record covers the same files.
        real = Path(release.HERE, "windows-chromium.sha256").read_text().splitlines()
        self.assertEqual([line.split()[1] for line in real], list(recorded))
        check = ubo["verify_runtime"]
        self.enterContext(patch.dict(check.__globals__, ROOT=Path(pins)))
        for unsigned in (True, False):
            check(archive(), names, unsigned=unsigned)
            # Mellow's own helper is newer than the runtime in every build.
            check(archive(**{"cef-ubo/mellowcef.dll": b"new"}), names, unsigned=unsigned)
            for data in ("cef-ubo/resources.pak", "cef-ubo/locales/en-US.pak"):
                with self.subTest(data), self.assertRaisesRegex(ValueError, "we tested"):
                    check(archive(**{data: b"other"}), names, unsigned=unsigned)
        for program in ("libcef.dll", "chrome_elf.dll", "mellowcef.exe"):
            other = archive(**{"cef-ubo/" + program: b"other"})
            with self.subTest(program), self.assertRaisesRegex(ValueError, program):
                check(other, names, unsigned=True)
            # The publisher's signature changes these. It is checked on its own.
            check(other, names, unsigned=False)
        extra = archive(**{"cef-ubo/locales/fr.pak": b"other"})
        with self.assertRaisesRegex(ValueError, "locales"):
            check(extra, names, unsigned=True)

    def test_signed_vendor_programs_are_never_replaced(self):
        with (
            patch.object(release.release_gecko, "check_zip"),
            zipfile.ZipFile(io.BytesIO(), "w") as archive,
        ):
            archive.writestr("cef-ubo/d3dcompiler_47.dll", b"changed")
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
