"""Run the Simulator script with stand-ins for Apple's tools."""

import json
import os
import shutil
import subprocess as sp
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DEVICES = {"devices": {"com.apple.CoreSimulator.SimRuntime.iOS-18-4": [
    {"isAvailable": True, "name": "iPhone 16", "udid": "PHONE"}]}}
FAILURE = {"testFailures": [{"failureText": "No report in 45 seconds\nApplication, 0x1, pid: 7"}]}

XCRUN = """#!/bin/sh
case "$*" in
  *--show-sdk-version*) echo 18.4 ;;
  "simctl list"*) cat "$FAKE/devices" ;;
  "simctl "*) echo "$*" >>"$FAKE/log" ;;
  "xcresulttool "*) cat "$FAKE/failure" ;;
esac
"""
# Each test takes the next word of its own list, pass or fail.
XCODEBUILD = """#!/bin/sh
for name in BrowserChecks SiteChecks; do
  case "$*" in *"$name"*)
    echo "$name" >>"$FAKE/log"
    read -r result <"$FAKE/$name"
    sed -i.old 1d "$FAKE/$name"
    [ "$result" = pass ]
    exit ;;
  esac
done
exit 9
"""


class Simulator(unittest.TestCase):
    def run_script(self, browser, sites, action="test"):
        with tempfile.TemporaryDirectory() as home:
            home = Path(home)
            (home / "scripts").mkdir()
            shutil.copy(ROOT / "scripts/test-ios-simulator.sh", home / "scripts")
            tools = home / "bin"
            tools.mkdir()
            uname = '#!/bin/sh\n[ "$1" = -m ] && echo arm64 || echo Darwin\n'
            for name, text in (("uname", uname), ("xcrun", XCRUN), ("xcodebuild", XCODEBUILD)):
                (tools / name).write_text(text)
                (tools / name).chmod(0o755)
            (home / "devices").write_text(json.dumps(DEVICES))
            (home / "failure").write_text(json.dumps(FAILURE))
            (home / "BrowserChecks").write_text("\n".join(browser) + "\n")
            (home / "SiteChecks").write_text("\n".join(sites) + "\n")
            (home / "log").touch()
            (home / "summary").touch()
            run = sp.run(
                ["bash", home / "scripts/test-ios-simulator.sh", action],
                env={
                    "PATH": f"{tools}:{os.environ['PATH']}",
                    "HOME": str(home),
                    "FAKE": str(home),
                    "GITHUB_ACTIONS": "true",
                    "GITHUB_STEP_SUMMARY": str(home / "summary"),
                },
                capture_output=True,
                text=True,
                timeout=60,
            )
            return run, (home / "log").read_text().splitlines(), (home / "summary").read_text()

    def test_each_test_gets_a_simulator_that_just_started(self):
        run, log, summary = self.run_script(["pass"], ["pass"])
        fresh = ["simctl shutdown PHONE", "simctl bootstatus PHONE -b"]
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(log, [*fresh, "BrowserChecks", *fresh, "SiteChecks"])
        self.assertNotIn("retry", summary + run.stdout)

    def test_a_retry_passes_but_never_in_silence(self):
        run, log, summary = self.run_script(["pass"], ["fail", "pass"])
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(log.count("SiteChecks"), 2)
        self.assertEqual(log.count("simctl bootstatus PHONE -b"), 3)
        for text in ("Failed the first time", "- No report in 45 seconds", "Passed on a retry"):
            self.assertIn(text, summary)
        self.assertNotIn("pid: 7", summary)
        self.assertIn("::warning title=Site check retried::", run.stdout)

    def test_a_real_failure_still_fails(self):
        run, log, summary = self.run_script(["pass"], ["fail", "fail", "pass"])
        self.assertNotEqual(run.returncode, 0)
        self.assertEqual(log.count("SiteChecks"), 2)
        self.assertIn("Failed again", summary)

    def test_the_browser_test_gets_no_second_chance(self):
        run, log, summary = self.run_script(["fail", "pass"], ["pass"])
        self.assertNotEqual(run.returncode, 0)
        self.assertEqual((log.count("BrowserChecks"), log.count("SiteChecks")), (1, 1))
        self.assertIn("**Browser test** · Failed", summary)
        self.assertIn("**Site check** · Passed", summary)


if __name__ == "__main__":
    unittest.main()
