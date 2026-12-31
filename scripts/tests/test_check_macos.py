import contextlib
import io
import os
import platform
import plistlib
import runpy
import subprocess as sp
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
checks = runpy.run_path(str(ROOT / "scripts/check-macos.py"))

# Stands in for mellow-desktop. It records each call and its environment, leaves
# test data behind and follows the fail, hang and leaders markers next to it.
BINARY = """#!/bin/sh
here=${0%/*}
printf '%s\\n' "$*" >> "$here/calls"
if [ "$1" = --version ]; then
    cat "$here/version"
    exit 0
fi
printf '%s\\t%s\\t%s\\t%s\\n' "$HOME" "$TMPDIR" "${MELLOW_GECKO-unset}" "$CFFIXED_USER_HOME" >> "$here/used"
: > "$HOME/.mellow-next"
mkdir "$TMPDIR/profile"
if [ "$1" = --check-webkit-comparison ]; then
    leaders=$(echo "$2" | tr , ' ')
    panes=$(echo "$leaders" | awk '{ print NF }')
    if [ -e "$here/leaders" ]; then
        leaders=$(cat "$here/leaders")
        [ "$leaders" ] || exit 0
    fi
    for engine in $leaders; do
        echo "$engine led all $panes panes through a hover, a click and scrolling in both directions."
    done
fi
echo "Report for $*"
if [ -e "$here/hang$1" ]; then
    sleep 60 &
    echo $! > "$here/helper"
    wait
fi
if [ -e "$here/fail$1" ]; then
    echo "Failed at reload" >&2
    exit 3
fi
"""
RENDERERS = "--check-renderers"
ENGINES = "--check-engines"
TABS = "--check-webkit-tabs"
SITES = "--check-webkit-sites"
CHROMIUM = "--check-webkit-comparison Chromium,WebKit 100"
GECKO = "--check-webkit-comparison WebKit,Gecko 100"
THREE = "--check-webkit-comparison Chromium,WebKit,Gecko 100"


class CheckMac(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name).resolve()
        self.scratch = root / "Scratch with spaces"
        self.scratch.mkdir()
        # Stands in for the owner's folders, so a mistake can't reach real ones.
        self.owner = root / "Owner"
        self.owner.mkdir()
        self.app = root / "Builds with spaces" / "Mellow Next.app"
        self.bin = self.app / "Contents/MacOS"
        self.bin.mkdir(parents=True)
        (self.bin / "mellow-desktop").write_text(BINARY)
        (self.bin / "mellow-desktop").chmod(0o755)
        (self.bin / "version").write_text("Mellow Next 1.2.3 · 0123456789ab\n")
        for context in [
            patch.object(tempfile, "tempdir", str(self.scratch)),
            patch.object(platform, "system", return_value="Darwin"),
            patch.dict(
                os.environ,
                {
                    "MELLOW_GECKO": "/another/firefox",
                    "CFFIXED_USER_HOME": str(self.owner),
                    "HOME": str(self.owner),
                    "TMPDIR": str(self.owner),
                },
            ),
        ]:
            context.start()
            self.addCleanup(context.stop)

    def build(self, *included):
        for name, path in checks["HELPERS"].items():
            if name in included:
                (self.app / path).parent.mkdir(parents=True, exist_ok=True)
                (self.app / path).touch()
        manifest = {"CFBundleExecutable": "mellow-desktop"}
        if "WebKit tabs" in included:
            manifest["MellowWebKitTabs"] = True
        if "WebKit" in included:
            manifest["NSAppTransportSecurity"] = {}
        (self.app / "Contents/Info.plist").write_bytes(plistlib.dumps(manifest))

    def run_checks(self, *args):
        output = io.StringIO()
        with contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
            try:
                status = checks["main"]([*args, str(self.app)])
            except SystemExit as stopped:
                status = stopped.code
        # No outcome may leave browser data behind or reach the owner's folders.
        self.assertEqual(list(self.scratch.iterdir()), [])
        self.assertEqual(list(self.owner.iterdir()), [])
        return status, output.getvalue()

    def calls(self):
        log = self.bin / "calls"
        return log.read_text().splitlines()[1:] if log.exists() else None

    def test_full_build_runs_every_check_with_private_folders(self):
        self.build("Chromium", "Gecko", "WebKit", "WebKit tabs")
        os.chdir(self.app.parent)
        self.addCleanup(os.chdir, ROOT)
        self.app = Path("Mellow Next.app")
        status, output = self.run_checks()
        self.assertEqual(status, 0, output)
        self.assertEqual(self.calls(), [RENDERERS, TABS, SITES, CHROMIUM, GECKO, THREE])
        self.assertIn("Mellow Next 1.2.3 · 0123456789ab", output)
        self.assertIn("This build includes Chromium, Gecko, WebKit.", output)
        self.assertIn("Keep the Mac unlocked", output)
        self.assertIn(f"Report for {CHROMIUM}", output)
        self.assertTrue(output.endswith("6 passed, 0 failed, 0 skipped\n"), output)
        homes = set()
        for line in (self.bin / "used").read_text().splitlines():
            home, temp, override, foundation_home = line.split("\t")
            self.assertEqual(home, foundation_home)
            self.assertEqual(override, "unset")
            for folder in (home, temp):
                self.assertEqual(Path(folder).parents[1], self.scratch)
            homes.add(home)
        self.assertEqual(len(homes), 6)

    def test_one_engine_skips_the_checks_that_need_more(self):
        self.build("Chromium")
        status, output = self.run_checks()
        self.assertEqual(status, 0, output)
        self.assertEqual(self.calls(), [ENGINES])
        self.assertNotIn("Keep the Mac unlocked", output)
        for skipped in [
            "Renderer restrictions: this build doesn’t include Gecko",
            "WebKit tabs: this build doesn’t include WebKit",
            "WebKit site data: this build doesn’t include WebKit",
            "WebKit comparison with Chromium: this build doesn’t include WebKit",
            "WebKit comparison with Gecko: this build doesn’t include WebKit or Gecko",
        ]:
            self.assertIn(f"SKIP  {skipped}\n", output)
        self.assertIn("1 passed, 0 failed, 5 skipped", output)

    def test_webkit_without_tabs_skips_the_tab_check_by_default(self):
        self.build("Gecko", "WebKit")
        status, output = self.run_checks()
        self.assertEqual(status, 0, output)
        self.assertEqual(self.calls(), [ENGINES, SITES, GECKO])
        self.assertIn("SKIP  WebKit tabs: WebKit tabs aren’t enabled", output)
        self.assertIn("3 passed, 0 failed, 3 skipped", output)

        (self.bin / "calls").unlink()
        status, output = self.run_checks("--webkit-tabs")
        self.assertEqual(status, 0, output)
        self.assertEqual(self.calls(), [ENGINES, TABS, SITES, GECKO])

        (self.bin / "calls").unlink()
        self.build()
        status, output = self.run_checks("--webkit-tabs")
        self.assertEqual(status, 2)
        self.assertIn("This build doesn’t include WebKit.", output)
        self.assertIsNone(self.calls())

    def test_failure_is_reported_after_the_remaining_checks(self):
        self.build("Chromium", "WebKit")
        (self.bin / f"fail{SITES}").touch()
        status, output = self.run_checks()
        self.assertEqual(status, 1)
        self.assertEqual(self.calls(), [ENGINES, SITES, CHROMIUM])
        self.assertIn("Failed at reload", output)
        self.assertIn("FAIL  WebKit site data: exit status 3 (", output)
        self.assertIn("PASS  WebKit comparison with Chromium: ", output)
        self.assertIn("2 passed, 1 failed, 3 skipped", output)

    def test_comparison_needs_a_finished_turn_from_every_engine(self):
        self.build("Chromium", "WebKit")
        for leaders in ["", "Chromium", "WebKit", "Chromium Gecko"]:
            with self.subTest(leaders=leaders):
                (self.bin / "leaders").write_text(leaders)
                status, output = self.run_checks()
                self.assertEqual(status, 1)
                self.assertEqual("No output." in output, not leaders)
                self.assertIn(
                    "FAIL  WebKit comparison with Chromium: the guide check ended early (",
                    output,
                )
                self.assertIn("PASS  WebKit site data: ", output)
                self.assertIn("2 passed, 1 failed, 3 skipped", output)
        (self.bin / "leaders").write_text("Chromium WebKit")
        self.assertEqual(self.run_checks()[0], 0)

        # A failure keeps its own status, even after every turn.
        (self.bin / "fail--check-webkit-comparison").touch()
        status, output = self.run_checks()
        self.assertEqual(status, 1)
        self.assertIn("FAIL  WebKit comparison with Chromium: exit status 3 (", output)

    def test_timeout_stops_the_check_with_its_helpers(self):
        self.build("Chromium", "Gecko")
        (self.bin / f"hang{RENDERERS}").touch()
        status, output = self.run_checks("--timeout", "0.5")
        self.assertEqual(status, 1)
        self.assertIn(f"Report for {RENDERERS}", output)
        self.assertIn("renderer restrictions: timed out after 0.5 s (", output)
        helper = int((self.bin / "helper").read_text())
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            try:
                os.kill(helper, 0)
            except ProcessLookupError:
                break
            time.sleep(0.05)
        else:
            self.fail("The helper outlived the check.")

    def test_interruption_removes_the_test_data(self):
        self.build("Chromium")
        wait = sp.Popen.wait
        interrupted = []

        def interrupt(child, timeout=None):
            if child.args[1:] == [ENGINES] and not interrupted:
                # Let the stand-in write its test data first.
                wait(child, timeout)
                interrupted.append(child)
                raise KeyboardInterrupt
            return wait(child, timeout)

        with patch.object(sp.Popen, "wait", interrupt):
            status, output = self.run_checks()
        self.assertEqual(status, 130)
        self.assertEqual(len(interrupted), 1)
        self.assertIn("Stopped before the checks finished.", output)
        self.assertNotIn("Summary", output)

    def test_only_a_mellow_build_on_a_mac_is_checked(self):
        self.build("Chromium")
        (self.bin / "version").write_text("Firefox 140\n")
        status, output = self.run_checks()
        self.assertEqual(status, 1)
        self.assertIn("No checks ran.", output)
        self.assertEqual(self.calls(), [])

        (self.bin / "calls").unlink()
        for damage in [
            lambda: (self.bin / "mellow-desktop").chmod(0o644),
            lambda: (self.app / "Contents/Info.plist").write_text("<plist"),
            lambda: (self.app / "Contents/Info.plist").unlink(),
        ]:
            damage()
            status, output = self.run_checks("--webkit-tabs")
            self.assertEqual(status, 2)
            self.assertIn("isn’t a Mellow Next.app.", output)
        self.build("Chromium")
        (self.bin / "mellow-desktop").chmod(0o755)
        for value in ("0", "-1", "inf", "nan"):
            self.assertEqual(self.run_checks("--timeout", value)[0], 2)
        with patch.object(platform, "system", return_value="Linux"):
            status, output = self.run_checks()
        self.assertEqual(status, 2)
        self.assertIn("Run this command on a Mac.", output)
        self.assertIsNone(self.calls())

    def test_plan_matches_the_builder_and_the_desktop_binary(self):
        # No Mac runs these tests. Pin the facts that the plan relies on.
        desktop = (ROOT / "crates/desktop/src/main.rs").read_text()
        everything = dict.fromkeys(["Chromium", "Gecko", "WebKit"], True)
        nothing = dict.fromkeys(everything, False)
        rows = checks["plan"](everything, True) + checks["plan"](nothing, False)
        self.assertEqual(len(rows), 12)
        for _, args, _, _ in rows:
            self.assertIn(f'"{args[0]}"', desktop)
        guide = (ROOT / "crates/desktop/src/page/comparison/guide.rs").read_text()
        self.assertIn(f'"{checks["LED"]}"', guide)
        self.assertIn('eq(["--version"])', desktop)
        sample = (ROOT / "crates/desktop/src/browser/sample.rs").read_text()
        self.assertIn("with --check-webkit-comparison Chromium,WebKit 100.", sample)
        # AppKit never returns from run(), so the verdict needs this hook.
        self.assertIn(
            '#[cfg(target_os = "macos")]\n            cx.on_app_quit(', sample
        )
        host = (ROOT / "crates/host/src/lib.rs").read_text()
        for path in checks["HELPERS"].values():
            self.assertIn(f'"{path.removeprefix("Contents/")}"', host)
        builder = (ROOT / "scripts/macos-app.sh").read_text()
        self.assertIn(
            "if [[ ${MELLOW_WITH_WEBKIT:-0} != 1 && "
            "${MELLOW_WITH_WEBKIT_TABS:-0} != 1 ]]; then\n"
            '    plutil -remove NSAppTransportSecurity "$contents/Info.plist"\n',
            builder,
        )
        manifest = plistlib.loads((ROOT / "artwork/Info.plist").read_bytes())
        self.assertIs(manifest["MellowWebKitTabs"], True)
        self.assertIn(
            "if [[ ${MELLOW_WITH_WEBKIT_TABS:-0} != 1 ]]; then\n"
            '    plutil -remove MellowWebKitTabs "$contents/Info.plist"\n',
            builder,
        )
        # The source kit is a Git archive, which keeps this mode.
        self.assertTrue(os.access(ROOT / "scripts/check-macos.py", os.X_OK))


if __name__ == "__main__":
    unittest.main()
