import sys
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import ci_checks as ci


class CheckSelection(unittest.TestCase):
    def test_mobile_and_desktop(self):
        self.assertEqual(ci.checks(["ios/MellowNext/Browsing.swift"]), {"ios"})
        self.assertEqual(
            ci.checks(["crates/desktop/src/page.rs"]), {"windows", "macos"}
        )
        self.assertEqual(
            ci.checks(["crates/desktop/src/page/webkit/navigation.rs"]), {"macos"}
        )
        self.assertEqual(ci.checks(["artwork/windows.rc"]), {"windows"})
        self.assertEqual(ci.checks(["scripts/windows-cross.sh"]), set())
        self.assertEqual(ci.checks(["scripts/prepare-personal.sh"]), set())
        self.assertEqual(ci.checks(["docs/HARDWARE.md", "README.md"]), set())

    def test_windows_engine(self):
        for path in [
            "scripts/windows-ladybird.py",
            "scripts/windows-ladybird.sha256",
            "crates/ladybird-browser/src/main.rs",
            "crates/desktop/src/browser/installed_ladybird.rs",
        ]:
            self.assertEqual(ci.checks([path]), {"ladybird", "windows"})
        self.assertEqual(ci.checks(["crates/host/tests/ladybird_browser.rs"]), {"ladybird"})
        self.assertEqual(
            ci.checks(["crates/host/src/pipe.rs"]), ci.DESKTOP | {"ladybird"}
        )

    def test_shared_contracts(self):
        for path in [
            "Cargo.lock",
            "crates/model/src/lib.rs",
            "crates/sites/src/lib.rs",
            "crates/new/Cargo.toml",
            ".github/workflows/checks.yml",
        ]:
            with self.subTest(path=path):
                self.assertEqual(ci.checks([path]), ci.ALL)

    def test_compiled_inputs(self):
        for name in ("sync", "session", "wire", "version", "zen"):
            self.assertEqual(
                ci.checks([f"crates/{name}/src/lib.rs"]), ci.ALL - {"ladybird"}
            )
        self.assertEqual(ci.checks(["crates/sync/tests/devices/visits.rs"]), {"core"})
        self.assertEqual(ci.checks(["scripts/tests/prior_gecko.py"]), ci.DESKTOP)
        self.assertEqual(ci.checks(["helpers/ladybird/example.html"]), {"macos"})
        # Session tests build the relay on both desktop runners.
        self.assertLessEqual(
            {"core", "windows", "macos"}, ci.checks(["crates/relay/src/lib.rs"])
        )
        # The WebKit policy tests also compile on Windows.
        self.assertIn(
            "windows", ci.checks(["crates/desktop/src/page/webkit/policy.rs"])
        )
        # The Linux lab embeds these documents.
        for name in ("APPLE", "BROWSER", "PERSONAL-SYNC"):
            self.assertIn("core", ci.checks([f"docs/{name}.md"]))

    def test_mac_ublock_helper(self):
        for path in [
            "helpers/cef/src/ubo/renderer.rs",
            "helpers/cef/Cargo.lock",
            "helpers/cef/experimental/macos.patch",
            "helpers/cef/experimental/check-macos.sh",
            "scripts/macos-cef.py",
        ]:
            with self.subTest(path=path):
                self.assertEqual(ci.checks([path]), {"macos"})

    def test_engine_sources_and_mobile(self):
        for path in ["helpers/gecko/profile.js", "crates/host/tests/web/chromium_stock.rs",
                     "crates/host/tests/web/comparison.rs"]:
            self.assertLessEqual({"core", "windows", "macos"}, ci.checks([path]))
            self.assertIn("desktop", ci.select([path])[1])
        self.assertEqual(ci.checks(["android/app/src/main/java/Tab.kt"]), {"android"})
        self.assertTrue(ci.select(["new-engine/adapter"])[2])

    def test_blocker_inputs(self):
        for path in ["crates/blocking/src/lib.rs", "crates/filters/src/lib.rs",
                     "crates/model/src/filters.rs", "resources/ublock/list.txt"]:
            self.assertEqual(ci.checks([path]), ci.ALL - {"android"})
        self.assertEqual(ci.checks(["crates/filters/catalog.json"]), {"core"})
        for path, group in [("helpers/cef/src/client.rs", "chromium"),
                            ("helpers/blocker-extension/manifest.json", "gecko"),
                            ("crates/ladybird-browser/src/main.rs", "ladybird")]:
            self.assertIn(group, ci.select([path])[1])

    def test_local_only(self):
        for path in [
            "vendor/gpui_renderer_wgpu/src/shaders.wgsl",
            "scripts/linux-package.sh",
            "scripts/test-swift.sh",
            "scripts/engine_updates.py",
            "scripts/engine_updates.json",
            ".github/workflows/engine-updates.yml",
        ]:
            with self.subTest(path=path):
                self.assertEqual(ci.checks([path]), set())

    @patch("ci_checks.subprocess.check_output")
    def test_whole_push(self, diff):
        diff.return_value = b"docs/guide.md\0" * 350 + b"ios/old\0artwork/windows.rc\0"
        self.assertEqual(ci.pushed("1" * 40), {"ios", "windows"})
        self.assertIn("--no-renames", diff.call_args.args[0])
        self.assertIn("1" * 40, diff.call_args.args[0])

    @patch("ci_checks.subprocess.check_output")
    def test_missing_base(self, diff):
        self.assertEqual(ci.pushed("0" * 40), ci.ALL)
        self.assertEqual(ci.pushed(None), ci.ALL)
        diff.assert_not_called()
        diff.side_effect = ci.subprocess.CalledProcessError(1, ["git"])
        self.assertEqual(ci.pushed("2" * 40), ci.ALL)
