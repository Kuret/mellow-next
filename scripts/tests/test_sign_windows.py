import hashlib
import runpy
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))
signing = runpy.run_path(str(SCRIPTS / "sign-windows.py"))


class SignWindows(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.tool = self.root / "SignTool.exe"
        self.tool.touch()
        self.cert = self.root / "publisher.cer"
        self.cert.write_bytes(b"public certificate")
        self.tsa = "https://timestamp.invalid/"

    def test_windows_store_signing_uses_sha256_and_verifies_each_result(self):
        signer = signing["sign_tool"](self.tool, self.cert, self.tsa)
        path = self.root / "mellowcef.dll"
        selector = hashlib.sha1(
            self.cert.read_bytes(), usedforsecurity=False
        ).hexdigest()
        with patch.object(subprocess, "run") as run:
            signer(path)
            sign, verify = run.call_args_list
            self.assertEqual(
                sign.args[0],
                [
                    self.tool,
                    "sign",
                    "/sha1",
                    selector,
                    "/fd",
                    "SHA256",
                    "/tr",
                    self.tsa,
                    "/td",
                    "SHA256",
                    path,
                ],
            )
            self.assertEqual(
                verify.args[0], [self.tool, "verify", "/pa", "/all", "/tw", path]
            )
            self.assertTrue(sign.kwargs["check"] and verify.kwargs["check"])

    def test_signing_requires_a_trusted_tool_and_timestamp_endpoint(self):
        for tool, tsa in (
            (Path("signtool.exe"), self.tsa),
            (self.tool, "https://name:password@timestamp.invalid/"),
            (self.tool, "http://timestamp.invalid/"),
        ):
            with self.assertRaises(ValueError):
                signing["sign_tool"](tool, self.cert, tsa)

    def test_changed_input_or_occupied_destination_never_reaches_signing(self):
        source = self.root / "source.zip"
        source.write_bytes(b"changed")
        sign = self.fail
        with self.assertRaisesRegex(ValueError, "trusted build"):
            signing["package"](source, "00" * 32, b"root", 42, self.root, sign)
        destination = self.root / signing["NAME"]
        destination.write_bytes(b"earlier")
        with self.assertRaisesRegex(ValueError, "existing"):
            signing["package"](source, "00" * 32, b"root", 42, self.root, sign)
        self.assertEqual(destination.read_bytes(), b"earlier")
        self.assertEqual(sorted(self.root.glob("*.zip")), sorted([source, destination]))
