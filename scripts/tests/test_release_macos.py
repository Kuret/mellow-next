import hashlib
import plistlib
import struct
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
from zipfile import ZipFile

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))
import release_macos as mac
from macho_fixture import library


class MacRelease(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.archive = Path(directory.name) / "browser.zip"

    def make(self, cpu=0x0100000C, desktop=b"", helper=b"", addon=None, framework=()):
        info = {
            "CFBundleIdentifier": mac.BUNDLE_ID,
            "CFBundleExecutable": mac.DESKTOP,
            "CFBundleVersion": "42",
        }
        executable = struct.pack("<IIII", 0xFEEDFACF, cpu, 0, 2)
        prefix = "Mellow Next.app/Contents/"
        with ZipFile(self.archive, "w") as archive:
            archive.writestr(prefix + "Info.plist", plistlib.dumps(info))
            archive.writestr(prefix + "_CodeSignature/CodeResources", b"fixture")
            archive.writestr(
                prefix + "MacOS/mellow-desktop",
                executable + b"MellowRelease/v1/stable/42/5\ntrust" + desktop,
            )
            archive.writestr(f"{prefix}{mac.GECKO}/Contents/MacOS/firefox", b"helper")
            chromium = f"{prefix}{mac.CHROMIUM}/Contents/"
            archive.writestr(chromium + "MacOS/mellowcef", b"helper" + helper)
            cef = mac.CEF["FRAMEWORK"]
            archive.writestr(
                f"{chromium}Frameworks/{cef}.framework/Versions/A/{cef}", library(*framework)
            )
            for name, body in (addon or {}).items():
                archive.writestr(f"{chromium}{mac.CEF['ADDON']}/{name}", body)
        return hashlib.sha256(self.archive.read_bytes()).hexdigest()

    def test_require_the_independently_recorded_digest_and_embedded_root(self):
        digest = self.make()
        mac.check_stable(self.archive, "macos-arm64", 42, digest.upper(), b"trust")
        for build, pin, root in (
            (42, "", b"trust"),
            (42, "00" * 32, b"trust"),
            (42, digest, b"wrong"),
            (43, digest, b"trust"),
        ):
            with (
                self.subTest(build=build, pin=pin, root=root),
                self.assertRaises(ValueError),
            ):
                mac.check_stable(self.archive, "macos-arm64", build, pin, root)

    def test_reject_swapped_intel_and_apple_silicon_packages(self):
        for product, cpu, other in (
            ("macos-x64", 0x01000007, "macos-arm64"),
            ("macos-arm64", 0x0100000C, "macos-x64"),
        ):
            digest = self.make(cpu)
            mac.check_stable(self.archive, product, 42, digest, b"trust")
            with self.assertRaisesRegex(ValueError, "executable"):
                mac.check_stable(self.archive, other, 42, digest, b"trust")

    def test_chromium_parts_in_the_package_belong_together(self):
        ubo = mac.CEF["UBO"]
        addon = {"manifest.json": b"{}"}
        parts = {
            "desktop": b"mellow-chromium/bundled-ubo/1",
            "helper": b"\0".join(ubo["EXPORTS"]),
            "addon": addon,
            "framework": [name.decode() for name in ubo["EXPORTS"]],
        }

        def check(**chosen):
            digest = self.make(**chosen)
            mac.check_stable(self.archive, "macos-arm64", 42, digest, b"trust")

        with patch.dict(ubo, TREE=mac.CEF["extension_digest"](addon)):
            check(**parts)
            for name in parts:
                with self.subTest(only=name), self.assertRaisesRegex(ValueError, "mixes"):
                    check(**{name: parts[name]})
                rest = {key: value for key, value in parts.items() if key != name}
                with self.subTest(without=name), self.assertRaisesRegex(ValueError, "mixes"):
                    check(**rest)
            with self.assertRaisesRegex(ValueError, "pinned"):
                check(**{**parts, "addon": {"manifest.json": b"{ }"}})
