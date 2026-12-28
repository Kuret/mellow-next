import hashlib
import io
import json
import os
import runpy
import subprocess as sp
import tarfile
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

driver = runpy.run_path(str(Path(__file__).resolve().parents[1] / "ladybird-local.py"))
toolchain = driver["toolchain"]
parse = driver["parse_result"]
times = dict.fromkeys(driver["TIMES"], 1)


def archive(root, name, body=b""):
    path = root / "ladybird.tar.gz"
    with tarfile.open(path, "w:gz") as tree:
        entry = tarfile.TarInfo(name)
        entry.size = len(body)
        tree.addfile(entry, io.BytesIO(body))
    return {"revision": "abc", "sha256": hashlib.sha256(path.read_bytes()).hexdigest()}


class LadybirdNative(unittest.TestCase):
    def test_extract_only_checked_archive(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            prepare = driver["prepare"]
            pin = archive(root, "ladybird-abc/Meta/ladybird.py", b"fixture")
            with self.assertRaises(ValueError):
                prepare(root, {**pin, "sha256": "0" * 64})
            self.assertFalse((root / "src").exists())
            source = prepare(root, pin)
            self.assertEqual((source / "Meta/ladybird.py").read_bytes(), b"fixture")
            self.assertEqual(prepare(root, pin), source)
            (root / "ladybird.tar.gz").write_bytes(b"modified")
            with self.assertRaises(ValueError):
                prepare(root, pin)

    def test_bad_extraction_is_never_reused(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            for name in [
                "another/Meta/ladybird.py",
                "ladybird-abc/README.md",
                "ladybird-abc/../escaped",
            ]:
                with self.assertRaises((ValueError, tarfile.FilterError)):
                    driver["prepare"](root, archive(root, name))
                self.assertFalse((root / "escaped").exists())
                self.assertFalse((root / "src").exists())

    def test_native_build_presets(self):
        for system, arch, compiler, triplet in [
            ("Linux", "x86_64", "clang", "x64-linux-dynamic"),
            ("Darwin", "arm64", "clang", "arm64-osx-dynamic"),
            ("Darwin", "x86_64", "clang", "x64-osx-dynamic"),
            ("Windows", "AMD64", "clang-cl", None),
        ]:
            with (
                self.subTest(system=system, arch=arch),
                tempfile.TemporaryDirectory() as work,
            ):
                source = Path(work) / "Mellow Next" / "src"
                tools = toolchain(system, arch)
                with patch.object(sp, "run") as run:
                    driver["build"](source, tools, "4")
                commands = [c.args[0] for c in run.call_args_list]
                configure = commands[-2]
                self.assertIn(f"-DCMAKE_C_COMPILER={compiler}", configure)
                self.assertIn("-DLADYBIRD_ENABLE_UPDATE_CHECK=OFF", configure)
                self.assertIn("-DLADYBIRD_ENABLE_SPARKLE=OFF", configure)
                self.assertIn(driver["TARGET"], commands[-1])
                self.assertTrue(any("project.cmake" in str(arg) for arg in configure))
                if triplet:
                    self.assertIn(f"-DVCPKG_TARGET_TRIPLET={triplet}", configure)
                    self.assertIn("deps", commands[-3])
                else:
                    self.assertNotIn("-DVCPKG_MANIFEST_INSTALL=OFF", configure)
                    self.assertFalse(any("deps" in cmd for cmd in commands))

    def test_no_mobile_fallback(self):
        for system in ("Android", "iOS"):
            with self.assertRaises(ValueError):
                toolchain(system, "arm64")

    def test_runner_does_not_inherit_the_profile_or_a_url(self):
        for system in ("Linux", "Windows", "Darwin"):
            with (
                tempfile.TemporaryDirectory() as work,
                patch.dict(
                    os.environ,
                    MELLOW_PROBE="https://invalid.test/",
                    MELLOW_SITES="saved",
                    SystemRoot=work,
                    HOME="original",
                    APPDATA="original",
                ),
                patch.object(sp, "run") as run,
            ):
                run.return_value.stdout = b"MLB1 " + json.dumps(times).encode()
                self.assertEqual(driver["check"](Path(work), system), times)
                args = run.call_args
                env = args.kwargs["env"]
                self.assertNotIn("MELLOW_PROBE", env)
                self.assertNotIn("MELLOW_SITES", env)
                self.assertNotIn("original", env.values())
                self.assertEqual(args.kwargs["stdin"], sp.DEVNULL)
                self.assertFalse(Path(args.kwargs["cwd"]).exists())
                command = args.args[0]
                self.assertEqual("--unshare-all" in command, system == "Linux")
                self.assertIn(driver["TARGET"], str(command[-1]))

    def test_success_requires_a_single_complete_result(self):
        def packet(record):
            return b"MLB1 " + json.dumps(record).encode() + b"\n"

        self.assertEqual(parse(b"diagnostic\n" + packet(times)), times)
        for invalid in [
            b"",
            packet(times) * 2,
            packet({}),
            packet([1, 2]),
            packet({**times, "dense_click_ms": -1}),
            packet({**times, "wheel_ms": True}),
        ]:
            with self.assertRaises(ValueError):
                parse(invalid)
