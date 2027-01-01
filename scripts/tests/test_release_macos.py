import hashlib
import plistlib
import struct
import sys
import tempfile
import unittest
from pathlib import Path
from zipfile import ZipFile

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))
import release_macos as mac
from cef_fixture import blocker


class MacRelease(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.archive = Path(directory.name) / "browser.zip"

    def make(self, cpu=0x0100000C, framework=mac.CEF["LINUX"]["CEF"]):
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
                executable + b"MellowRelease/v1/stable/42/5\ntrust" + mac.CEF["LINUX"]["WEB"],
            )
            for bundle, name in [(mac.GECKO, "firefox"), (mac.CHROMIUM, "mellowcef")]:
                archive.writestr(
                    f"{prefix}{bundle}/Contents/MacOS/{name}", mac.CEF["LINUX"]["WEB"]
                )
            name = mac.CEF["FRAMEWORK"]
            archive.writestr(
                f"{prefix}{mac.CHROMIUM}/Contents/Frameworks/{name}.framework/Versions/A/{name}",
                framework,
            )
            for name, body in blocker().items():
                archive.writestr(f"{prefix}Resources/{name}", body)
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

    def test_reject_another_cef(self):
        digest = self.make(framework=b"158.0.6")
        with self.assertRaisesRegex(ValueError, "CEF framework"):
            mac.check_stable(self.archive, "macos-arm64", 42, digest, b"trust")
