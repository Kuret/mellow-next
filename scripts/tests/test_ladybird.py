import hashlib
import io
import json
import os
import platform
import runpy
import subprocess as sp
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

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

    def test_guide_rejects_paths_and_unsupported_combinations_before_build(self):
        for args in [
            ["--alpha", "--guide"],
            ["--alpha", "--check-guide"],
            ["--alpha", "--verify-guide"],
            ["--check-guide", "--verify-guide"],
            ["--guide", "--verify-guide"],
            ["--verify-guide", "--engines", "Ladybird", "file:///test"],
            ["--verify-guide", "--zoom", "201"],
            ["--zoom", "120"],
            ["--check-guide", "--engines", "Gecko"],
            ["--guide", "--zoom", "0"],
            ["--guide", "--zoom", "250"],
            ["--guide", "--engines", "Chromium", "Gecko"],
            ["--guide", "--engines", "Ladybird", "Ladybird"],
            ["--guide", "--engines", "Ladybird", "https://invalid.test"],
            ["--guide", "--profile", "other"],
        ]:
            with (
                self.subTest(args=args),
                patch.object(sys, "argv", ["ladybird-local.py", *args]),
                patch.object(sys, "stderr", io.StringIO()),
                patch.object(platform, "system", return_value="Darwin"),
                patch.object(platform, "machine", return_value="arm64"),
                patch.object(sp, "run") as run,
                self.assertRaises(SystemExit) as result,
            ):
                driver["main"]()
            self.assertEqual(result.exception.code, 2)
            run.assert_not_called()

    def test_comparison_only_launches_after_the_native_test(self):
        for system in ["Windows", "Darwin", "Linux"]:
            with self.subTest(system=system), tempfile.TemporaryDirectory() as work:
                root = Path(work) / "build with spaces"
                binary = (
                    root
                    / "bin"
                    / (driver["GUIDE"] + (".exe" if system == "Windows" else ""))
                )
                binary.parent.mkdir(parents=True)
                binary.touch()
                compare = driver["compare"]
                with patch.object(sp, "run") as run:
                    compare(root, system, 2, ["Gecko,Ladybird", "125"])
                check, launch = run.call_args_list
                self.assertIn(
                    "ladybird_guide::compiled_page_needs_no_origin", check.args[0]
                )
                self.assertEqual(
                    launch.args[0][-3:], ["--compare-guide", "Gecko,Ladybird", "125"]
                )
                for step in (check, launch):
                    self.assertTrue(step.kwargs["check"])
                    self.assertEqual(
                        step.kwargs["env"]["MELLOW_LADYBIRD_GUIDE"], str(binary)
                    )
                    self.assertIn("--target-dir", step.args[0])
                    self.assertNotIn("--profile", step.args[0])
                with patch.object(sp, "run") as run:
                    compare(root, system, 2, ["Ladybird,Chromium", "125"], verify=True)
                    self.assertEqual(len(run.call_args_list), 2)
                    for step in run.call_args_list:
                        self.assertEqual(step.kwargs["env"]["MELLOW_GUIDE_VERIFY"], "1")
                with (
                    patch.dict(os.environ, MELLOW_GUIDE_VERIFY="1"),
                    patch.object(sp, "run") as run,
                ):
                    compare(root, system, 2, ["Ladybird,Chromium", "100"])
                    for step in run.call_args_list:
                        self.assertNotIn("MELLOW_GUIDE_VERIFY", step.kwargs["env"])
                with patch.object(sp, "run") as run:
                    compare(root, system, 2, None)
                    self.assertEqual(run.call_count, 1)
                with patch.object(
                    sp, "run", side_effect=sp.CalledProcessError(1, ["cargo"])
                ) as run:
                    with self.assertRaises(sp.CalledProcessError):
                        compare(root, system, 2, ["Ladybird,Chromium", "100"])
                    self.assertEqual(run.call_count, 1)

    def test_guide_selection_preserves_the_leader(self):
        options = driver["guide_options"]
        parser = Mock()
        defaults = SimpleNamespace(
            guide=True,
            verify_guide=False,
            check_guide=False,
            alpha=False,
            engines=None,
            zoom=None,
        )
        self.assertEqual(
            options(parser, defaults, "Windows"), ["Ladybird,Chromium", "100"]
        )
        defaults.engines = ["Gecko", "Ladybird", "WebKit"]
        defaults.zoom = 125
        self.assertEqual(
            options(parser, defaults, "Linux"), ["Gecko,Ladybird,WebKit", "125"]
        )
        defaults.guide = False
        defaults.verify_guide = True
        defaults.engines = ["Ladybird", "WebKit"]
        self.assertEqual(
            options(parser, defaults, "Darwin"), ["Ladybird,WebKit", "125"]
        )
        parser.error.assert_not_called()
        options(parser, defaults, "Windows")
        parser.error.assert_called_once()

    def test_guide_is_a_compiled_document_with_no_external_resources(self):
        assets = runpy.run_path(str(driver["HELPER"] / "guide.py"))
        html = assets["document"](driver["HELPER"])
        self.assertIn("default-src 'none'", html)
        self.assertIn("img-src data:", html)
        self.assertIn("connect-src 'none'", html)
        self.assertNotIn("/stillwater.jpg", html)
        self.assertEqual(html.count("data:image/jpeg;base64,"), 1)
        self.assertGreater(len(list(assets["generate"](html))), 4)
        with self.assertRaises(ValueError):
            list(assets["generate"](')MLB_GUIDE"'))

    def test_guide_observer_is_separate_from_the_manual_page(self):
        assets = runpy.run_path(str(driver["HELPER"] / "guide.py"))
        html = assets["document"](driver["HELPER"])
        check = (driver["HELPER"] / "guide-check.html").read_text(encoding="utf-8")
        self.assertNotIn("event.isTrusted", html)
        self.assertIn("event.isTrusted", check)
        generated = "\n".join(assets["generate"](html, check))
        self.assertIn('if (verify) guide.append(R"MLB_GUIDE(' + check, generated)
        for invalid in [')MLB_GUIDE"', "ä" * 8001]:
            with self.assertRaises(ValueError):
                list(assets["generate"](html, invalid))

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
