"""Guard the optional native patch and the Windows cross-build inputs."""

import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from helpers.gecko import compositor


class SourceBuild(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)

    def test_require_the_browser_sandbox_signed_extensions_and_wasm(self):
        config = self.root / "config/autoconf.mk"
        config.parent.mkdir()
        entries = [f"{flag} = 1\n" for flag in compositor.SANDBOXES]
        config.write_text("".join(entries))
        compositor.verify_config(self.root)
        for flag, entry in zip(compositor.SANDBOXES, entries, strict=True):
            for replacement in ["", f"{flag} = 0\n", entry + f"{flag} = 0\n"]:
                with self.subTest(flag=flag, replacement=replacement):
                    config.write_text("".join(entries).replace(entry, replacement))
                    with self.assertRaisesRegex(ValueError, flag):
                        compositor.verify_config(self.root)

    def test_compat_build_checks_both_compilers_and_the_sysroot(self):
        obj = self.root / "linux"
        sysroot = self.root / "sysroot"
        sysroot.mkdir()
        stamp = sysroot / ".mellow-source"
        stamp.write_text(compositor.INPUTS[compositor.SYSROOT][1])
        config = obj / "config/autoconf.mk"
        config.parent.mkdir(parents=True)
        flags = [f"{flag} = 1" for flag in compositor.SANDBOXES]
        flags.append("MOZ_STDCXX_COMPAT = 1")
        tools = [
            f"{flag}_BASE_FLAGS = --sysroot {sysroot} -std=gnu++20"
            for flag in ("CC", "CXX", "HOST_CC", "HOST_CXX")
        ]
        data = "\n".join(flags + tools)
        config.write_text(data)
        compositor.verify_config(obj, compat=True)
        for broken in [
            data.replace(flags[-1], "MOZ_STDCXX_COMPAT = 0"),
            *(data.replace(line, "") for line in tools),
            *(data.replace(line, line + " --sysroot /elsewhere") for line in tools),
            data.replace(str(sysroot), str(sysroot) + "-different"),
        ]:
            config.write_text(broken)
            with self.assertRaises(ValueError):
                compositor.verify_config(obj, compat=True)
        config.write_text(data)
        stamp.write_text("changed")
        with self.assertRaisesRegex(ValueError, "different Linux sysroot"):
            compositor.verify_config(obj, compat=True)

    def test_mixer_labels_require_the_matching_linux_library(self):
        obj = self.root / "linux"
        config = obj / "config/autoconf.mk"
        config.parent.mkdir(parents=True)
        config.write_text("".join(f"{flag} = 1\n" for flag in compositor.SANDBOXES))
        marker = obj / "mellow-audio.sha256"
        marker.write_text(compositor.build.digest(compositor.AUDIO_PATCH))
        stage = obj / "dist/firefox"
        license_file = self.root / "src/media/libcubeb/LICENSE"
        license_file.parent.mkdir(parents=True)
        license_file.write_text("cubeb")
        names = (compositor.HERE / "linux.files").read_text().splitlines()
        for name in names:
            path = stage / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(b"test")
        library = stage / "libxul.so"
        output = self.root / "app"
        with (
            patch.object(compositor, "AUDIO_OUT", self.root),
            patch.object(compositor.build, "verify_stage"),
        ):
            with self.assertRaisesRegex(ValueError, "audio patch"):
                compositor.copy_linux_audio(output)
            library.write_bytes(b"Mellow Next audio\0")
            with self.assertRaisesRegex(ValueError, "different build"):
                compositor.copy_linux_audio(output)
            self.assertFalse(output.exists())
            (stage / "mellow-audio.sha256").write_text(compositor.audio_digest(library))
            (stage / "libxul.so.sig").write_text("stale")
            compositor.copy_linux_audio(output)
            self.assertFalse((output / "gecko/libxul.so.sig").exists())
            self.assertTrue((output / "credits/gecko/compositor/audio.patch").is_file())
            self.assertTrue((output / "credits/gecko/cubeb-license.txt").is_file())
            self.assertEqual(
                (output / "gecko/mellow-audio.sha256").read_text().strip(),
                compositor.build.digest(output / "gecko/libxul.so"),
            )
            marker.write_text("earlier")
            with self.assertRaisesRegex(ValueError, "current audio patch"):
                compositor.copy_linux_audio(output)

    def test_windows_test_runtime_contains_only_this_build(self):
        obj = self.root / "windows"
        stage = obj / "dist/firefox"
        dest = self.root / "dest"
        dest.mkdir()
        (obj / "config").mkdir(parents=True)
        (obj / "config/autoconf.mk").write_text(
            "".join(f"{flag} = 1\n" for flag in compositor.SANDBOXES)
        )
        stamp = obj / "mellow-compositor.sha256"
        stamp.write_text("stale")
        names = (compositor.HERE / "windows.files").read_text().splitlines()
        self.assertIn("xul.dll", names)
        self.assertNotIn("mellow-ubo.xpi", names)
        self.assertFalse(any(name.endswith(".sig") for name in names))
        for name in (*names, "firefox.exe.sig", "profile/cookies.sqlite"):
            path = stage / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(b"test")
        with (
            patch.object(compositor, "OUT", self.root),
            patch.object(compositor.build, "verify_stage") as verify,
        ):
            with self.assertRaisesRegex(ValueError, "WebRender patch"):
                compositor.copy_windows_for_test(dest)
            stamp.write_text(compositor.build.digest(compositor.PATCH))
            compositor.copy_windows_for_test(dest)
            verify.assert_called_once_with(stage)
            self.assertEqual((dest / "gecko/xul.dll").read_bytes(), b"test")
            self.assertFalse((dest / "gecko/profile").exists())
            self.assertFalse((dest / "gecko/firefox.exe.sig").exists())
            with self.assertRaises(FileExistsError):
                compositor.copy_windows_for_test(dest)
            (stage / "firefox.exe").unlink()
            (stage / "firefox.exe").symlink_to(stage / "xul.dll")
            with self.assertRaisesRegex(ValueError, "invalid Gecko"):
                compositor.copy_windows_for_test(dest)

    def test_private_version_history(self):
        with self.assertRaisesRegex(ValueError, "Git index"):
            compositor.version_file(self.root)
        subprocess.run(["git", "init", "-q", "-b", "master"], cwd=self.root, check=True)
        path = self.root / "config/milestone.txt"
        path.parent.mkdir()
        path.write_text("162.0.2\n")
        for _ in range(2):
            compositor.version_file(self.root)
        self.assertEqual(
            subprocess.check_output(["git", "ls-files"], cwd=self.root),
            b"config/milestone.txt\n",
        )

    def test_patch_reuses_an_exact_match_and_rejects_drift(self):
        subprocess.run(["git", "init", "-q", "-b", "master"], cwd=self.root, check=True)
        diff = self.root / "example.patch"
        diff.write_text(
            "--- a/one\n+++ b/one\n@@ -1,2 +1,2 @@\n header\n-original\n+patched\n"
        )
        path = self.root / "one"
        path.write_text("header\noriginal\n")
        with patch.object(compositor, "PATCH", diff):
            compositor.patch_source(self.root)
            compositor.patch_source(self.root)
            self.assertEqual(path.read_text(), "header\npatched\n")
            path.write_text("header\nunrelated\n")
            with self.assertRaisesRegex(ValueError, "WebRender patch"):
                compositor.patch_source(self.root)
            self.assertEqual(path.read_text(), "header\nunrelated\n")

    def test_cpp_fixes_do_not_modify_the_shared_toolchain(self):
        header = self.root / "dwrite_3.h"
        header.write_text("virtual HRESULT STDMETHODCALLTYPE GetGlyphImageFormats_(\n")
        foundation = self.root / "windows.foundation.h"
        foundation.write_text("enum PropertyType {\n")
        out = self.root / "private"
        compositor.patched_headers(self.root, out)
        self.assertIn("GetGlyphImageFormats_(", header.read_text())
        self.assertIn("GetGlyphImageFormats(", (out / header.name).read_text())
        self.assertEqual(foundation.read_text(), "enum PropertyType {\n")
        self.assertEqual(
            (out / foundation.name).read_text(), "enum PropertyType : int {\n"
        )
        compositor.patched_headers(out, self.root / "again")
        header.write_text("changed method\n")
        with self.assertRaisesRegex(ValueError, "dwrite_3"):
            compositor.patched_headers(self.root, out)
