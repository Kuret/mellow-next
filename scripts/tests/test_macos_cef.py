import io
import json
import plistlib
import runpy
import subprocess as sp
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

cef = runpy.run_path(str(Path(__file__).resolve().parents[1] / "macos-cef.py"))


class MacCef(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        # The temporary folder on a Mac is behind a link.
        self.root = Path(temp.name).resolve() / "Bundle with spaces"
        self.sdk = self.root / "SDK" / (cef["FRAMEWORK"] + ".framework")
        (self.sdk / "Resources").mkdir(parents=True)
        (self.sdk / "Resources" / "Info.plist").write_bytes(
            plistlib.dumps({"CFBundleExecutable": cef["FRAMEWORK"]})
        )
        self.libs = self.sdk / "Libraries"
        self.libs.mkdir()
        (self.sdk / cef["FRAMEWORK"]).touch()
        for name in ("libcef_sandbox.dylib", "libvulkan.dylib", "other.json"):
            (self.libs / name).touch()
        self.bins = {
            name: self.root / name for name in ("mellowcef", "mellowcef_helper")
        }
        for path in self.bins.values():
            path.write_text(path.name)

    def test_build_messages_identify_the_sdk_and_binaries(self):
        records = [
            {
                "reason": "compiler-artifact",
                "target": {"name": name},
                "executable": str(path),
            }
            for name, path in self.bins.items()
        ]
        records.append(
            {
                "reason": "build-script-executed",
                "package_id": "registry+https://example.test#cef-dll-sys@158.1.1+158.0.7",
                "linked_paths": [f"native={self.sdk.parent}", "native=/unused"],
            }
        )

        def parse():
            return cef["products"](map(json.dumps, records))

        with self.assertRaises(ValueError):
            parse()
        records.append({"reason": "build-finished", "success": True})
        self.assertEqual(parse(), (self.sdk, self.bins))
        records.pop(0)
        with self.assertRaises(ValueError):
            parse()

    @patch.object(sp, "check_output", return_value="arm64\n")
    @patch.object(sp, "run")
    def test_signed_bundle_layout_is_relocatable(self, run, _archs):
        order = cef["stage"](self.root, self.sdk, self.bins)
        lib1, lib2, framework, *helpers, root = order
        self.assertEqual(
            [lib1.name, lib2.name], ["libcef_sandbox.dylib", "libvulkan.dylib"]
        )
        self.assertEqual(
            {p.name for p in helpers},
            {
                f"mellowcef Helper{suffix}.app"
                for suffix in ("", " (Renderer)", " (Plugin)", " (GPU)", " (Alerts)")
            },
        )
        self.assertEqual(run.call_count, 4)
        run.reset_mock()
        cef["sign"](order)
        calls = [call.args[0] for call in run.call_args_list]
        self.assertEqual([c[-1] for c in calls if "--sign" in c], order)
        self.assertEqual(
            calls[-1], ["codesign", "--verify", "--deep", "--strict", root]
        )
        moved = root.rename(self.root / "Mellow Next.app")
        nested = moved / "Contents" / "Frameworks"
        bundle = nested / framework.name
        self.assertEqual(
            (bundle / "Versions/Current").resolve(strict=True), bundle / "Versions/A"
        )
        ids = set()
        for path in [moved, *[nested / h.name for h in helpers]]:
            info = plistlib.loads((path / "Contents/Info.plist").read_bytes())
            self.assertTrue(info["LSUIElement"])
            ids.add(info["CFBundleIdentifier"])
            folder = path / "Contents/MacOS"
            expected = "mellowcef" if path == moved else "mellowcef_helper"
            self.assertEqual(
                (folder / info["CFBundleExecutable"]).read_text(), expected
            )
            # Same paths as cef::LibraryLoader and cef::Sandbox.
            loader = (
                folder
                / ("../Frameworks" if path == moved else "../../..")
                / framework.name
            )
            for item in (
                cef["FRAMEWORK"],
                "Libraries/libcef_sandbox.dylib",
                "Resources/Info.plist",
            ):
                self.assertEqual(
                    (loader / item).resolve(strict=True), bundle / "Versions/A" / item
                )
        self.assertEqual(len(ids), 6)

    def test_refuse_an_incomplete_framework_before_signing(self):
        (self.libs / "libcef_sandbox.dylib").unlink()
        with self.assertRaisesRegex(ValueError, "sandbox"):
            cef["stage"](self.root, self.sdk, self.bins)

    @patch.object(sp, "check_output", return_value="x86_64 arm64\n")
    @patch.object(sp, "run")
    def test_verify_each_slice_of_every_universal_binary(self, run, _archs):
        cef["stage"](self.root, self.sdk, self.bins)
        checked = {}
        for call in run.call_args_list:
            tool, path, flag, arch = call.args[0]
            self.assertEqual((tool, flag), ("lipo", "-verify_arch"))
            self.assertTrue(call.kwargs["check"])
            checked.setdefault(path, []).append(arch)
        self.assertEqual(len(checked), 4)
        for archs in checked.values():
            self.assertEqual(archs, ["x86_64", "arm64"])

    @patch.object(sp, "check_output", return_value="arm64")
    @patch.object(sp, "run", side_effect=sp.CalledProcessError(1, ["lipo"]))
    def test_mixed_architectures_stop_packaging(self, run, _archs):
        with self.assertRaises(sp.CalledProcessError):
            cef["stage"](self.root, self.sdk, self.bins)
        self.assertEqual(run.call_args.args[0][-2:], ["-verify_arch", "arm64"])

    def test_programs_of_another_build_are_refused(self):
        linux = cef["LINUX"]
        whole = {
            "browser": linux["WEB"], "helper": linux["HELPER_WEB"], "framework": linux["CEF"],
        }
        cef["check_parts"](*map(io.BytesIO, whole.values()))
        for name in whole:
            parts = whole | {name: b"earlier build"}
            with self.subTest(name), self.assertRaisesRegex(ValueError, name):
                cef["check_parts"](*map(io.BytesIO, parts.values()))
