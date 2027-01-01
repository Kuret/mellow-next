import hashlib
import plistlib
import runpy
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))
sys.path.insert(0, str(Path(__file__).resolve().parent))
import release_macos as mac
from macho_fixture import library

tools = runpy.run_path(str(SCRIPTS / "sign-macos.py"))
TEAM = "TESTTEAM01"
IDENTITY = "Developer ID Application: Release Test (TESTTEAM01)"


def plist(path, **entries):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(plistlib.dumps(entries))


class SignMac(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name).resolve()
        self.app = self.root / mac.APP
        self.contents = self.app / "Contents"
        self.desktop = self.contents / "MacOS" / mac.DESKTOP
        self.cef = self.contents / mac.CHROMIUM
        self.gecko = self.contents / mac.GECKO
        plist(
            self.contents / "Info.plist",
            CFBundleIdentifier=mac.BUNDLE_ID,
            CFBundleExecutable=mac.DESKTOP,
            CFBundleVersion="42",
        )
        plist(self.cef / "Contents/Info.plist", CFBundleExecutable="mellowcef")
        for role in mac.CEF["ROLES"]:
            name = "mellowcef Helper" + (f" ({role})" if role else "")
            plist(
                self.cef
                / "Contents/Frameworks"
                / (name + ".app")
                / "Contents/Info.plist",
                CFBundleExecutable=name,
            )
        plist(self.gecko / "Contents/Info.plist", CFBundleExecutable="firefox")
        for line in (mac.release_gecko.HELPER / "macos.files").read_text().splitlines():
            if ".app/Contents/MacOS/" in line:
                binary = self.gecko / "Contents" / line
                plist(binary.parents[1] / "Info.plist", CFBundleExecutable=binary.name)
        for unit in mac.code(self.app):
            unit.binary.parent.mkdir(parents=True, exist_ok=True)
            unit.binary.write_bytes(b"fixture")
        self.framework = (
            self.cef / "Contents/Frameworks" / (mac.CEF["FRAMEWORK"] + ".framework")
            / "Versions/A" / mac.CEF["FRAMEWORK"]
        )
        self.framework.write_bytes(library())
        self.desktop.write_bytes(b"MellowRelease/v1/stable/42/5\ntrust")
        addon = self.gecko / "Contents/Resources/mellow-ubo.xpi"
        addon.parent.mkdir(exist_ok=True)
        addon.write_bytes(b"")
        self.enterContext(
            patch.object(mac.release_gecko, "BLOCKER_SHA256", mac.release_gecko.EMPTY)
        )

    def inspect(self):
        with (
            patch.object(subprocess, "check_output", return_value="arm64\n"),
            patch.object(subprocess, "run") as run,
        ):
            product, order = mac.inspect_bundle(self.app, 42, b"trust")
        self.assertEqual(product, "macos-arm64")
        self.assertEqual(len(order), 31)
        self.assertEqual(len(run.call_args_list), len(order) - 1)
        return order

    def test_only_selected_engine_processes_receive_jit(self):
        order = self.inspect()
        self.assertEqual(
            {unit.target.name for unit in order if unit.jit},
            {
                "mellowcef Helper (Renderer).app",
                "mellowcef Helper (GPU).app",
                "plugin-container.app",
                "gpu-helper.app",
                "media-plugin-helper.app",
                "Mellow Gecko.app",
            },
        )
        self.assertEqual(order[-1].target, self.app)
        for index, unit in enumerate(order):
            self.assertFalse(
                any(parent.target in unit.target.parents for parent in order[:index])
            )
        commands = []

        def capture(command, check):
            self.assertTrue(check)
            commands.append(command)
            if "--entitlements" in command:
                path = command[command.index("--entitlements") + 1]
                self.assertEqual(
                    plistlib.loads(path.read_bytes()),
                    {"com.apple.security.cs.allow-jit": True},
                )

        with patch.object(subprocess, "run", side_effect=capture):
            tools["sign"](order, IDENTITY, TEAM)
        self.assertEqual(len(commands), len(order))
        for command, item in zip(commands, order, strict=True):
            self.assertEqual(command[-1], item.target)
            self.assertNotIn("--deep", command)
            self.assertIn("--timestamp", command)
            self.assertEqual(command[command.index("--options") + 1], "runtime")
            self.assertEqual("--entitlements" in command, item.jit)

    def test_patched_chromium_is_signed_like_the_stock_one(self):
        stock = self.inspect()
        ubo = mac.CEF["UBO"]
        names = [name.decode() for name in ubo["EXPORTS"]]
        addon = {"manifest.json": b"{}", "js/background.js": b"block()"}
        folder = self.cef / "Contents" / mac.CEF["ADDON"]
        for name, body in addon.items():
            (folder / name).parent.mkdir(parents=True, exist_ok=True)
            (folder / name).write_bytes(body)
        helper = self.cef / "Contents/MacOS/mellowcef"
        helper.write_bytes("\0".join(names).encode())

        def inspect():
            with (
                patch.object(subprocess, "check_output", return_value="arm64\n"),
                patch.object(subprocess, "run"),
            ):
                return mac.inspect_bundle(self.app, 42, b"trust")[1]

        with patch.dict(ubo, TREE=mac.CEF["extension_digest"](addon)):
            # The framework is still stock, and the desktop would accept that.
            with self.assertRaisesRegex(ValueError, "mixes"):
                inspect()
            self.framework.write_bytes(library(*names))
            with self.assertRaisesRegex(ValueError, "mixes"):
                inspect()
            with self.desktop.open("ab") as desktop:
                desktop.write(b"mellow-chromium/bundled-ubo/1")
            self.assertEqual(inspect(), stock)
            (folder / "js/background.js").write_bytes(b"allow()")
            with self.assertRaisesRegex(ValueError, "pinned"):
                inspect()

    def test_unexpected_binary_or_link_stops_before_signing(self):
        outside = self.root / "other"
        outside.touch()
        for path in [
            self.contents / "MacOS/unexpected",
            self.gecko / "Contents/Resources/other.dylib",
        ]:
            path.touch()
            with self.assertRaisesRegex(ValueError, "Unexpected executable"):
                self.inspect()
            path.unlink()
        self.desktop.unlink()
        self.desktop.symlink_to(outside)
        with self.assertRaisesRegex(ValueError, "Unexpected link"):
            self.inspect()

    def test_finish_checks_the_extracted_copy_before_releasing_it(self):
        evidence = []
        reject = True

        def execute(*args):
            evidence.append(args)
            if args[:2] == ("ditto", "-c"):
                args[-1].write_bytes(b"signed zip")
            if args[0] == "syspolicy_check" and reject:
                raise subprocess.CalledProcessError(1, args)

        def inspect(app, build, root):
            return "macos-arm64", [app]

        name = self.root / mac.NAMES["macos-arm64"]
        finish = tools["finish"]
        with patch.dict(
            finish.__globals__,
            run=execute,
            verify=lambda order, team: None,
            inspect_bundle=inspect,
        ):
            with self.assertRaises(subprocess.CalledProcessError):
                finish(self.root, TEAM, 42, b"trust")
            self.assertFalse(name.exists())
            reject = False
            output, digest = finish(self.root, TEAM, 42, b"trust")
        self.assertEqual(output, name)
        self.assertEqual(digest, hashlib.sha256(name.read_bytes()).hexdigest())
        self.assertEqual(evidence[-2][:3], ("xcrun", "stapler", "validate"))
        self.assertEqual(evidence[-1][:2], ("syspolicy_check", "distribution"))
        self.assertEqual(evidence[-1][-1], evidence[-2][-1])
        self.assertIn("unpacked", evidence[-1][-1].parts)

    def test_only_the_expected_team_can_sign(self):
        with self.assertRaises(ValueError):
            tools["sign"]([], IDENTITY, "TESTTEAM02")
        with self.assertRaises(ValueError):
            tools["requirement"]('invalid" or true')
        with self.assertRaises(ValueError):
            tools["sign"]([], "Apple Development: Test (TESTTEAM01)", TEAM)

    def test_each_nested_signature_is_checked_before_the_app(self):
        order = self.inspect()
        authorized = {unit.target for unit in order if unit.jit}

        def entitlement(command):
            return plistlib.dumps(tools["JIT"]) if command[-1] in authorized else b""

        with (
            patch.object(subprocess, "run") as run,
            patch.object(subprocess, "check_output", side_effect=entitlement),
        ):
            tools["verify"](order, TEAM)
            calls = run.call_args_list
            self.assertEqual(len(calls), len(order) + 1)
            for item, call in zip(order, calls[:-1], strict=True):
                command = call.args[0]
                self.assertEqual(command[-1], item.target)
                rule = command[command.index("-R") + 1]
                self.assertIn("1.2.840.113635.100.6.1.13", rule)
                self.assertIn('leaf[subject.OU] = "TESTTEAM01"', rule)
                self.assertTrue(call.kwargs["check"])
            self.assertIn("--deep", calls[-1].args[0])
            authorized.add(self.app)
            with self.assertRaisesRegex(ValueError, "entitlements"):
                tools["verify"](order, TEAM)
