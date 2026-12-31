import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

EXPERIMENT = Path(__file__).resolve().parents[2] / "helpers/cef/experimental"
with patch.object(sys, "path", [str(EXPERIMENT), *sys.path]), patch.dict(sys.modules):
    for module in ("build", "windows", "windows_toolchain"):
        sys.modules.pop(module, None)
    import build
    import windows
    import windows_toolchain as tools


class ChromiumCrossBuild(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)

    def test_windows_uses_pinned_toolchain_and_unmodified_linux_defaults(self):
        generator = self.root / "cef/tools/gn_args.py"
        generator.parent.mkdir(parents=True)
        generator.write_text("result['alternate_cdm_storage_id_key'] = '" + "1" * 32 + "'")
        root = self.root / "build tools/sysroot"
        settings = windows.arguments(self.root, root).decode().splitlines()
        self.assertIn('target_os = "win"', settings)
        self.assertIn("disable_fieldtrial_testing_config = true", settings)
        self.assertIn(f'windows_sdk_path = "{root}/Windows Kits/10"', settings)
        self.assertIn(f'windows_sdk_version = "{tools.KIT}"', settings)
        self.assertIn("is_component_build = false", settings)
        self.assertIn("generate_about_credits = true", settings)
        self.assertNotIn("enable_linux_installer = false", settings)
        self.assertIn("enable_linux_installer = false", build.SETTINGS.read_text())
        with self.assertRaisesRegex(ValueError, "GN path"):
            windows.arguments(self.root, root / "$var")
        generator.write_text("")
        with self.assertRaisesRegex(ValueError, "CEF version"):
            windows.arguments(self.root, root)

    def test_header_spelling_does_not_replace_a_real_file(self):
        original = self.root / "ObjBase.h"
        original.write_text("original")
        existing = self.root / "objbase.h"
        existing.write_text("existing")
        for _ in range(2):
            tools.aliases([self.root], ["OBJBASE.H", "objbase.h", "Other.h"])
        self.assertEqual(existing.read_text(), "existing")
        self.assertFalse((self.root / "Other.h").exists())
        self.assertTrue((self.root / "OBJBASE.H").is_symlink())
        link = self.root / "sub/redirect.h"
        tools.link(original, link)
        tools.link(existing, link)
        self.assertEqual(link.read_text(), "existing")
        with self.assertRaises(FileExistsError):
            tools.link(original, existing)

    def test_xwin_never_accepts_the_license_implicitly(self):
        class Exe:
            def read(self):
                return b"xwin"

        class Stop(Exception):
            pass

        for accept in (False, True):
            with self.subTest(accept=accept), patch.object(tools.tarfile, "open") as tar:
                tar.return_value.__enter__.return_value.extractfile.return_value = Exe()
                with patch.object(tools, "run", side_effect=Stop) as run:
                    with self.assertRaises(Stop):
                        tools.microsoft(self.root, accept)
                    args = run.call_args.args
                    self.assertEqual("--accept-license" in args, accept)
                    self.assertIn("--include-atl", args)
                    self.assertIn("x86_64,x86", args)
                    manifest = json.loads((self.root / "vschannel.json").read_text())
                    self.assertEqual(manifest["channelItems"], [tools.PINS["vs_manifest"]])

    def test_cef_requires_both_extension_exports_and_the_pinned_version(self):
        version = self.root / "gen/cef/include/cef_version.h"
        version.parent.mkdir(parents=True)
        version.write_text('#define CEF_VERSION "other"\n')
        with self.assertRaisesRegex(ValueError, "CEF version"):
            build.verify_windows(self.root)
        version.write_text(f'#define CEF_VERSION "{build.SOURCES["cef"]["version"]}"\n')
        flags = self.root / "gen/components/variations/service/buildflags.h"
        flags.parent.mkdir(parents=True)
        flags.write_text("#define BUILDFLAG_INTERNAL_FIELDTRIAL_TESTING_ENABLED() (1)\n")
        with self.assertRaisesRegex(ValueError, "field trial"):
            build.verify_windows(self.root)
        flags.write_text("#define BUILDFLAG_INTERNAL_FIELDTRIAL_TESTING_ENABLED() (0)\n")
        with patch.object(build, "run") as readobj:
            for names in ("", "cef_mellow_background_v1", "cef_mellow_blocker_status_v2"):
                readobj.return_value = names
                with self.assertRaisesRegex(ValueError, "Missing export"):
                    build.verify_windows(self.root)
            readobj.return_value = "cef_mellow_background_v1\ncef_mellow_blocker_status_v2"
            build.verify_windows(self.root)
            readobj.assert_called_with(
                self.root, "llvm-readobj", "--coff-exports", "libcef.dll", capture=True
            )
