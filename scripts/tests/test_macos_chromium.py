import hashlib
import io
import json
import os
import plistlib
import re
import subprocess as sp
import sys
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "helpers/cef/experimental"))
import build
import macos

GENERATOR = "    result['alternate_cdm_storage_id_key'] = '968b476909da4373b08903c28e859454'\n"


def originals(root, patches):
    """Rebuild just enough of each file for every hunk to find its place."""
    files = {}
    name = None
    for line in patches.read_text().splitlines():
        if line.startswith("--- a/"):
            name = line[6:]
            files[name] = {}
        elif name and (hunk := re.match(r"@@ -(\d+)", line)):
            row = int(hunk[1])
        elif name and line[:1] in (" ", "-", "") and not line.startswith("---"):
            files[name][row] = line[1:]
            row += 1
    for name, rows in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        last = max(rows)
        path.write_text(
            "".join(rows.get(n, f"// line {n}") + "\n" for n in range(1, last + 1))
        )


class MacChromium(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name).resolve()
        self.work = self.root / "work"
        self.source = self.work / "src"
        environment = patch.dict(os.environ, GIT_CEILING_DIRECTORIES=str(self.root))
        environment.start()
        self.addCleanup(environment.stop)

    def prepare(self):
        """A finished preparation, without Chromium."""
        self.source.mkdir(parents=True)
        tools = self.source / "cef/tools"
        tools.mkdir(parents=True)
        (tools / "gn_args.py").write_text(GENERATOR)
        for name in build.SOURCES["before_patch"]:
            path = self.source / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(name)
        stamp = json.dumps(macos.fingerprint(self.source, "arm64"))
        (self.work / "prepared.json").write_text(stamp)

    def test_the_shared_patch_still_matches_the_shipped_linux_and_windows_runtimes(self):
        # Changing one byte makes both verified runtimes unusable until each
        # is compiled again. Put macOS changes in macos.patch.
        self.assertEqual(
            build.digest(build.PATCH),
            "d6b03929807194fa5ae8fead866e80e23dc7216c75503b19863c15435889251b",
        )
        self.assertNotIn("IS_MAC", build.PATCH.read_text())

    def test_both_patches_apply_in_order_and_move_the_extension_only_on_a_mac(self):
        originals(self.source, build.PATCH)
        with self.assertRaises(sp.CalledProcessError), patch("sys.stderr"):
            macos.apply(self.source, macos.MAC_PATCH)
        macos.apply(self.source, build.PATCH, macos.MAC_PATCH)
        text = (self.source / "extensions/browser/manifest_v2_util.cc").read_text()
        mac, other = re.search(r"#if BUILDFLAG\(IS_MAC\)\n(.*?)#else\n(.*?)#endif", text, re.S).groups()
        self.assertIn('exe.DirName().AppendASCII("Resources/mellow-ublock")', mac)
        self.assertEqual(other.strip(), 'path == exe.AppendASCII("mellow-ublock") &&')
        self.assertEqual(text.count("build/build_config.h"), 1)
        changed = {
            line[6:] for line in macos.MAC_PATCH.read_text().splitlines() if line.startswith("+++ b/")
        }
        # The preparation stamp only covers these files.
        self.assertLessEqual(changed, set(build.SOURCES["before_patch"]))

    def test_settings_follow_linux_except_for_the_platform(self):
        self.prepare()
        for arch in macos.ARCHES:
            settings = dict(
                line.split(" = ") for line in macos.arguments(arch, self.source).splitlines()
            )
            self.assertEqual(settings["target_os"], '"mac"')
            self.assertEqual(settings["target_cpu"], f'"{arch}"')
            self.assertEqual(settings["use_system_xcode"], "true")
            self.assertEqual(
                settings["alternate_cdm_storage_id_key"], '"968b476909da4373b08903c28e859454"'
            )
            for name in ("is_official_build", "is_component_build", "dcheck_always_on"):
                self.assertEqual(settings[name], "false")
            self.assertFalse({n for n in settings if n.startswith("use_qt") or "linux" in n})
        (self.source / "cef/tools/gn_args.py").write_text("")
        with self.assertRaisesRegex(ValueError, "CEF version"):
            macos.arguments("arm64", self.source)

    def test_every_tool_is_pinned_for_one_mac_processor(self):
        linux = {tool["dest"] for tool in build.SOURCES["tools"]}
        for host, other in (("arm64", "amd64"), ("x86_64", "arm64")):
            tools = [*macos.PINS["common"], *macos.PINS[host]]
            self.assertEqual(len({tool["filename"] for tool in tools}), len(tools))
            for tool in tools:
                self.assertTrue(tool["url"].startswith("https://"))
                self.assertRegex(tool["sha256"], r"\A[a-f0-9]{64}\Z")
                self.assertNotIn("linux", tool["url"].lower())
                self.assertNotIn(other, tool["url"])
                self.assertNotIn("..", Path(tool["dest"]).parts)
            # The source archive or Linux build leaves ELF files in these.
            replaced = {tool["dest"] for tool in tools if tool.get("replace")}
            self.assertLessEqual(
                {
                    "third_party/cpython3/host",
                    "third_party/ninja",
                    "third_party/devtools-frontend/src/third_party/esbuild",
                    "third_party/llvm-build/Release+Asserts",
                    "third_party/rust-toolchain",
                },
                replaced,
            )
            self.assertIn("buildtools/linux64", linux)
            self.assertIn("buildtools/mac", {tool["dest"] for tool in tools})

    def test_tool_packages_keep_programs_executable_and_cannot_escape(self):
        def package(*entries):
            path = self.root / "tool.zip"
            with zipfile.ZipFile(path, "w") as archive:
                for name, mode in entries:
                    entry = zipfile.ZipInfo(name)
                    entry.external_attr = mode << 16
                    archive.writestr(entry, name)
            return path

        dest = self.root / "tools"
        build.unpack(
            package(("bin/gn", 0o100500), ("LICENSE", 0o100400), (".cipdpkg/manifest.json", 0o100400)),
            dest,
        )
        self.assertEqual((dest / "bin/gn").stat().st_mode & 0o777, 0o700)
        self.assertEqual((dest / "LICENSE").stat().st_mode & 0o777, 0o600)
        self.assertFalse((dest / ".cipdpkg").exists())
        for entry in (("../gn", 0o100500), ("/gn", 0o100500), ("gn", 0o120777)):
            with self.subTest(entry=entry), self.assertRaisesRegex(ValueError, "Unexpected entry"):
                build.unpack(package(entry), dest)

    def test_linux_tools_from_the_source_archive_are_replaced(self):
        cache = self.work / "cache"
        cache.mkdir(parents=True)

        def archive(name, files):
            path = cache / name
            with tarfile.open(path, "w:xz") as output:
                for file, body in files.items():
                    item = tarfile.TarInfo(file)
                    item.size = len(body)
                    output.addfile(item, io.BytesIO(body))
            return {
                "url": "https://tools.test/" + name, "filename": name,
                "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
            }

        llvm = "third_party/llvm-build/Release+Asserts"
        chromium = archive("chromium.tar.xz", {"chromium/tool/elf": b"linux", "chromium/keep/file": b"x"})
        tools = [
            dict(archive("one.tar.xz", {"cr_build_revision": b"wrong"}), dest=llvm, replace=True),
            dict(archive("two.tar.xz", {"extra": b"mac"}), dest=llvm),
            dict(archive("three.tar.xz", {"macho": b"mac"}), dest="tool", replace=True),
        ]
        with (
            patch.dict(build.SOURCES, chromium=chromium),
            self.assertRaisesRegex(ValueError, "LLVM toolchain"),
        ):
            build.checkout(self.work, self.source, tools)
        self.assertEqual([p.name for p in (self.source / "tool").iterdir()], ["macho"])
        # Two archives share this folder. Neither may remove the other.
        self.assertEqual(len(list((self.source / llvm).iterdir())), 2)
        self.assertTrue((self.source / "keep/file").is_file())

    def test_an_interrupted_or_outdated_preparation_is_never_resumed(self):
        self.prepare()
        self.assertEqual(macos.prepared_source(self.work, "arm64"), self.source)
        with self.assertRaisesRegex(macos.Problem, "new --work"):
            macos.prepared_source(self.work, "x86_64")
        (self.source / "extensions/browser/manifest_v2_util.cc").write_text("edited")
        with self.assertRaisesRegex(macos.Problem, "new --work"):
            macos.prepared_source(self.work, "arm64")
        (self.work / "prepared.json").unlink()
        with self.assertRaisesRegex(macos.Problem, "stopped while unpacking"):
            macos.prepared_source(self.work, "arm64")

    def test_a_mac_that_is_not_ready_gets_the_command_to_fix_it(self):
        ready = {
            "xcode-select": "/Applications/Xcode.app/Contents/Developer",
            "xcodebuild": "Xcode 27.0",
            "--show-sdk-version": "27.0",
            "metal": "Apple metal version 32023",
        }
        self.work.mkdir()

        def check(free=100, work=self.work, **changes):
            tools = ready | {key.replace("_", "-"): value for key, value in changes.items()}

            def output(*command):
                return next((v for k, v in tools.items() if k in command), None)

            with (
                patch.object(macos, "output", output),
                patch.object(macos.shutil, "disk_usage", return_value=SimpleNamespace(free=free * 1e9)),
                patch.object(macos.shutil, "which", return_value="/usr/bin/tool"),
                patch("sys.stderr", new_callable=io.StringIO) as stderr,
            ):
                macos.check_host(work, work / "src")
            return stderr.getvalue()

        self.assertEqual(check(), "")
        for message, changes in (
            ("Install Xcode from", {"xcode_select": None}),
            ("xcode-select --switch", {"xcode_select": "/Library/Developer/CommandLineTools"}),
            ("license accept", {"xcodebuild": None}),
            ("downloadComponent MetalToolchain", {"metal": None}),
            ("needs 60 GB", {"free": 59}),
            ("without spaces", {"work": self.root / "my work"}),
        ):
            with self.subTest(message=message), self.assertRaisesRegex(macos.Problem, message):
                check(**changes)
        for version, accepted in (("14.5", False), ("", False), ("15.0", True), ("26.4", True), ("26.5", True)):
            ready["--show-sdk-version"] = version
            with self.subTest(version=version):
                if accepted:
                    self.assertEqual("isn’t tested" in check(), version != "26.5")
                else:
                    with self.assertRaisesRegex(macos.Problem, "macOS 15 SDK"):
                        check()
        ready["--show-sdk-version"] = "27.0"
        self.source.mkdir()
        self.assertEqual(check(free=21), "")

    def framework(self, parent):
        root = parent / (macos.FRAMEWORK + ".framework")
        version = root / "Versions/A"
        (version / "Resources").mkdir(parents=True)
        (version / macos.FRAMEWORK).write_bytes(b"binary")
        (version / "Resources/Info.plist").write_bytes(
            plistlib.dumps({"CFBundleExecutable": macos.FRAMEWORK})
        )
        return root

    def test_packaging_accepts_only_a_finished_patched_runtime(self):
        self.prepare()
        runtime = macos.output_directory(self.work, "arm64")
        generated = runtime / "gen/cef/include/cef_version.h"
        flags = runtime / "gen/components/variations/service/buildflags.h"
        for path in (generated, flags):
            path.parent.mkdir(parents=True)
        generated.write_text(f'#define CEF_VERSION "{build.SOURCES["cef"]["version"]}"\n')
        flags.write_text("#define BUILDFLAG_INTERNAL_FIELDTRIAL_TESTING_ENABLED() (0)\n")
        (runtime / "args.gn").write_text(macos.arguments("arm64", self.source))
        self.framework(runtime)
        exports = "".join(f"00000000 T _{name}\n" for name in macos.SYMBOLS)

        def check(archs="arm64\n", symbols=exports, arch="arm64"):
            answers = {"lipo": archs, "nm": symbols}
            with patch.object(sp, "check_output", lambda command, text: answers[command[0]]):
                return macos.verified_runtime(self.work, arch)

        self.assertEqual(check(), runtime)
        with self.assertRaisesRegex(ValueError, "Missing export cef_mellow_background_v1"):
            check(symbols=exports.splitlines()[0])
        # A longer name must not pass for the one the helper loads.
        with self.assertRaisesRegex(ValueError, "Missing export"):
            check(symbols=exports.replace("_v2", "_v20"))
        for archs in ("x86_64\n", "x86_64 arm64\n"):
            with self.assertRaisesRegex(ValueError, "Expected the arm64"):
                check(archs=archs)
        with self.assertRaises(FileNotFoundError):
            check(arch="x64")
        flags.write_text("#define BUILDFLAG_INTERNAL_FIELDTRIAL_TESTING_ENABLED() (1)\n")
        with self.assertRaisesRegex(ValueError, "field trial"):
            check()
        (runtime / "args.gn").write_text("is_debug = true\n")
        with self.assertRaisesRegex(ValueError, "settings changed"):
            check()


if __name__ == "__main__":
    unittest.main()
