import itertools
import json
import os
import plistlib
import re
import runpy
import shutil
import subprocess as sp
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
from zipfile import ZipFile, ZipInfo

sys.path.insert(0, str(Path(__file__).resolve().parent))
from macho_fixture import library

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


UBO = cef["UBO"]
SYMBOLS = b"\0".join(UBO["EXPORTS"])
MARKER = b"mellow-chromium/bundled-ubo/1"
PATCHES = [name.decode() for name in UBO["EXPORTS"]]
ADDON = {"manifest.json": b"{}", "js/background.js": b"block()", "img/icon.svg": b"<svg/>"}


class UblockBundle(unittest.TestCase):
    """Each part of the nested app can come from the wrong build."""

    def setUp(self):
        MacCef.setUp(self)
        self.enterContext(patch.dict(UBO, TREE=cef["extension_digest"](ADDON)))
        self.archive = self.root / "ublock.zip"
        with ZipFile(self.archive, "w") as archive:
            archive.writestr(ZipInfo("uBlock0.chromium/"), b"")
            for name, body in ADDON.items():
                archive.writestr("uBlock0.chromium/" + name, body)
        self.framework(*PATCHES)

    def output(self, command, text):
        self.assertTrue(text)
        self.assertEqual(command[0], "lipo")
        return "arm64\n"

    def framework(self, *symbols):
        for path in (self.sdk / cef["FRAMEWORK"], self.sdk / "Versions/A" / cef["FRAMEWORK"]):
            if path.is_file():
                path.write_bytes(library(*symbols))

    def stage(self, helper=True, archive=True):
        out = self.root / f"out-{len(list(self.root.glob('out-*')))}"
        out.mkdir()
        self.bins["mellowcef"].write_bytes(b"helper" + (SYMBOLS if helper else b""))
        with (
            patch.object(sp, "check_output", side_effect=self.output),
            patch.object(sp, "run"),
        ):
            order = cef["stage"](out, self.sdk, self.bins, self.archive if archive else None)
        return order[-1]

    def check(self, root, desktop=None):
        with patch.object(sp, "check_output", side_effect=self.output):
            return cef["check_app"](root, desktop)

    def test_digest_matches_the_one_in_the_helper(self):
        source = (cef["ROOT"] / "helpers/cef/src/ubo/package.rs").read_text()
        table = source.split("const FINGERPRINT: [u8; 32] = [")[1].split("];")[0]
        digest = bytes(int(value, 16) for value in re.findall(r"0x(\w\w)", table)).hex()
        pinned = runpy.run_path(str(cef["ROOT"] / "scripts/windows-ubo.py"))["TREE"]
        self.assertEqual(digest, pinned)

    def test_complete_apps_of_both_kinds_pass(self):
        root = self.stage()
        self.assertTrue(self.check(root))
        self.assertTrue(self.check(root, b"desktop" + MARKER))
        self.framework()
        root = self.stage(helper=False, archive=False)
        self.assertFalse(self.check(root, b"desktop"))
        self.assertFalse((root / "Contents" / cef["ADDON"]).exists())

    def test_every_mix_of_stock_and_patched_parts_fails(self):
        for helper, archive, framework, desktop in itertools.product((False, True), repeat=4):
            self.framework(*(PATCHES if framework else ()))
            root = self.stage(helper, archive)
            marker = b"desktop" + (MARKER if desktop else b"")
            with self.subTest(helper=helper, archive=archive, framework=framework, desktop=desktop):
                if len({helper, archive, framework, desktop}) == 1:
                    self.assertEqual(self.check(root, marker), helper)
                else:
                    with self.assertRaisesRegex(ValueError, "mixes"):
                        self.check(root, marker)

    def test_framework_with_only_one_of_the_patches_fails(self):
        self.framework(PATCHES[0])
        with self.assertRaisesRegex(ValueError, "mixes"):
            self.check(self.stage())
        # A file that isn't the framework at all has no symbols either.
        (self.sdk / cef["FRAMEWORK"]).write_bytes(b"something else")
        with self.assertRaisesRegex(ValueError, "Mac library"):
            self.check(self.stage(helper=False, archive=False))

    def test_extension_is_private_to_the_owner_and_complete(self):
        folder = self.stage() / "Contents" / cef["ADDON"]
        files = {
            path.relative_to(folder).as_posix(): path.read_bytes()
            for path in folder.rglob("*") if path.is_file()
        }
        self.assertEqual(files, ADDON)
        for path in [folder, *folder.rglob("*")]:
            mode = 0o755 if path.is_dir() else 0o644
            self.assertEqual(path.stat().st_mode & 0o777, mode, path)

    def test_changed_added_removed_or_linked_extension_files_fail(self):
        def change(folder):
            (folder / "js/background.js").write_bytes(b"allow()")

        def add(folder):
            (folder / "extra.js").touch()

        def remove(folder):
            (folder / "img/icon.svg").unlink()

        def link(folder):
            path = folder / "js/background.js"
            path.rename(self.root / "background.js")
            path.symlink_to(self.root / "background.js")

        for damage, error in (
            (change, "pinned"), (add, "pinned"), (remove, "pinned"), (link, "link"),
        ):
            root = self.stage()
            damage(root / "Contents" / cef["ADDON"])
            with self.subTest(damage.__name__), self.assertRaisesRegex(ValueError, error):
                self.check(root)

    def test_archive_with_other_contents_is_never_packaged(self):
        with ZipFile(self.archive, "a") as archive:
            archive.writestr("uBlock0.chromium/extra.js", b"")
        with self.assertRaisesRegex(ValueError, "pinned"):
            self.stage()

    def test_our_versioned_framework_gets_the_same_layout_as_the_sdk(self):
        def layout(root):
            return {
                path.relative_to(root).as_posix(): os.readlink(path) if path.is_symlink() else None
                for path in root.rglob("*")
            }

        flat = layout(self.stage())
        version = self.sdk / "Versions/A"
        version.mkdir(parents=True)
        for name in (cef["FRAMEWORK"], "Libraries", "Resources"):
            (self.sdk / name).rename(version / name)
            (self.sdk / name).symlink_to(Path("Versions/Current") / name)
        (version.parent / "Current").symlink_to("A")
        self.assertEqual(layout(self.stage()), flat)

    def run_main(self, *arguments):
        """Run the command with its two inputs, up to the signature."""
        out = self.root / "output"
        out.mkdir(exist_ok=True)
        signed = []
        with (
            patch.dict(
                cef["main"].__globals__,
                products=lambda _messages: (self.sdk, self.bins),
                sign=signed.extend,
            ),
            patch.object(sp, "check_output", side_effect=self.output),
            patch.object(sp, "run"),
            patch.dict(UBO, extension=lambda _work, _archive: self.archive),
            patch.object(sys, "argv", ["macos-cef.py", str(out), *map(str, arguments)]),
        ):
            cef["main"]()
        return signed[-1]

    def test_a_helper_never_gets_the_other_runtime_by_accident(self):
        self.bins["mellowcef"].write_bytes(SYMBOLS)
        with self.assertRaisesRegex(ValueError, "mixes"):
            self.run_main()
        self.bins["mellowcef"].write_bytes(b"stock")
        for arguments in (["--ubo-fixture"], ["--ubo-work", self.root]):
            with self.assertRaisesRegex(ValueError, "mixes"):
                self.run_main(*arguments)
        self.assertEqual(list((self.root / "output").iterdir()), [])

    def test_fixture_pairs_the_ublock_helper_with_stock_cef(self):
        self.bins["mellowcef"].write_bytes(SYMBOLS)
        self.framework()
        root = self.run_main("--ubo-fixture")
        self.assertTrue((root / "Contents" / cef["ADDON"] / "manifest.json").is_file())
        # The refusal test needs this app. No package can contain it.
        with self.assertRaisesRegex(ValueError, "mixes"):
            self.check(root)
        shutil.rmtree(self.root / "output")
        self.framework(*PATCHES)
        with self.assertRaisesRegex(ValueError, "stock CEF"):
            self.run_main("--ubo-fixture")

    def test_patched_app_has_its_notices(self):
        self.bins["mellowcef"].write_bytes(SYMBOLS)
        runtime = self.root / "runtime"
        work = self.root / "work"
        credits = runtime / "gen/components/resources/about_credits.html"
        for path, body in {
            runtime / "args.gn": b"args",
            credits: b"x" * 100_000,
            work / "src/LICENSE": b"Chromium",
            work / "src/cef/LICENSE.txt": b"CEF",
        }.items():
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(body)
        self.sdk.rename(runtime / self.sdk.name)
        self.sdk = self.root / "must not be used"
        found = lambda _work, _binary: runtime
        with patch.dict(cef["main"].__globals__, patched_runtime=found):
            root = self.run_main("--ubo-work", work)
            names = {path.name for path in (root / "Contents/Resources/Credits").iterdir()}
            self.assertEqual(
                names,
                {*cef["NOTICES"], "args.gn", "LICENSE.txt", "Chromium-LICENSE.txt", "CREDITS.html"},
            )
            shutil.rmtree(self.root / "output")
            credits.write_bytes(b"sample credits page" + b"x" * 100_000)
            with self.assertRaisesRegex(ValueError, "about_credits"):
                self.run_main("--ubo-work", work)

    def test_runtime_matches_the_processor_of_the_helper(self):
        sys.path.insert(0, str(UBO["CEF"]["HERE"]))
        self.addCleanup(sys.path.remove, str(UBO["CEF"]["HERE"]))
        import macos

        with patch.object(macos, "verified_runtime", side_effect=lambda work, arch: arch):
            for archs, expected in (("arm64", "arm64"), ("x86_64", "x64"), ("x86_64 arm64", None)):
                with patch.object(sp, "check_output", return_value=archs + "\n"):
                    if expected:
                        self.assertEqual(cef["patched_runtime"](self.root, "helper"), expected)
                    else:
                        with self.assertRaisesRegex(ValueError, "one processor"):
                            cef["patched_runtime"](self.root, "helper")
