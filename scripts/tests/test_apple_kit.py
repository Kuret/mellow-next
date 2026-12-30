import plistlib
import runpy
import subprocess as sp
import tempfile
import unittest
from pathlib import Path
from zipfile import ZipFile

kit = runpy.run_path(str(Path(__file__).resolve().parents[1] / "apple-kit.py"))


class AppleKit(unittest.TestCase):
    def test_mac_webkit_http_exceptions_cover_only_the_two_loopback_literals(self):
        manifest = kit["ROOT"] / "artwork" / "Info.plist"
        policy = plistlib.loads(manifest.read_bytes())["NSAppTransportSecurity"]
        self.assertEqual(
            policy,
            {
                "NSExceptionDomains": {
                    host: {"NSExceptionAllowsInsecureHTTPLoads": True}
                    for host in ("127.0.0.1", "::1")
                }
            },
        )

    def test_device_and_simulator_are_different_platforms(self):
        check = kit["check_platform"]
        for target, names in [
            ("iphoneos", ["ios", "2"]),
            ("iphonesimulator", ["iossimulator", "7"]),
        ]:
            for name in names:
                check([f"platform {name}", "minos 14.0", "minos 17.0"], target)
            for bad in [
                [],
                ["platform macos", "minos 14.0"],
                ["platform ios", "platform iossimulator", "minos 17.0"],
                [f"platform {names[0]}", "minos 17.1"],
                [f"platform {names[0]}", "minos 17.0", "cmd LC_VERSION_MIN_MACOSX"],
            ]:
                with self.assertRaises(ValueError):
                    check(bad, target)

    def test_source_bundle_only_uses_committed_files(self):
        with tempfile.TemporaryDirectory() as work:
            folder = Path(work)
            root = folder / "source"
            root.mkdir()

            def git(*args):
                return sp.check_output(
                    [
                        "git",
                        "-c",
                        "user.name=Kit",
                        "-c",
                        "user.email=kit@test.invalid",
                        "-c",
                        "commit.gpgsign=false",
                        "-c",
                        "core.hooksPath=/dev/null",
                        *args,
                    ],
                    cwd=root,
                    text=True,
                ).strip()

            git("init", "--quiet", "-b", "master")
            entry = root / "test.sh"
            entry.write_text("committed")
            entry.chmod(0o755)
            for relative in (".gitattributes", "crates/version/revision"):
                target = root / relative
                target.parent.mkdir(parents=True, exist_ok=True)
                # The test can also run inside an already expanded source kit.
                target.write_bytes(
                    b"$Format:%H$\n" if relative.endswith("revision")
                    else (kit["ROOT"] / relative).read_bytes()
                )
            git("add", "test.sh", ".gitattributes", "crates/version/revision")
            git("commit", "-m", "Sample")
            entry.write_text("local")
            (root / ".lab").mkdir()
            (root / ".lab/pair").write_text("private")
            archive = folder / kit["SOURCE"]
            revision, snapshot = kit["snapshot"](root, archive)
            self.assertEqual(revision, git("rev-parse", "HEAD"))
            self.assertEqual((snapshot / "test.sh").read_text(), "committed")
            self.assertEqual((snapshot / "crates/version/revision").read_text().strip(), revision)
            self.assertFalse((snapshot / ".lab").exists())
            with ZipFile(archive) as source:
                self.assertEqual(source.comment.decode(), revision)
                self.assertTrue(
                    source.getinfo("Mellow-Next/test.sh").external_attr >> 16 & 0o100
                )

            # A private file even in the commit makes publication fail closed.
            git("add", ".lab/pair")
            git("commit", "-m", "Invalid input")
            with self.assertRaises(ValueError):
                kit["snapshot"](root, archive)
