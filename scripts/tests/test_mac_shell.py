"""macOS ships Bash 3.2. A script it can't parse stops halfway."""

import os
import re
import subprocess as sp
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCRIPTS = (
    "scripts/desktop-lab.sh",
    "scripts/macos-app.sh",
    "helpers/cef/experimental/check-macos.sh",
)
NEWER = re.compile(
    r"\[\[[^\n]*\s-v\s|\b(?:mapfile|readarray)\b|\b(?:declare|local) -[a-zA-Z]*[An]\b"
    r"|\$\{\w+(?:\^|,|@[A-Za-z]\})|&>>|\|&|\bwait -n\b"
)
# The newest system shell on a Mac. Set this to another Bash 3.2 elsewhere.
BASH = os.environ.get("MELLOW_TEST_BASH", "/bin/bash")


class MacShell(unittest.TestCase):
    def test_scripts_use_only_what_bash_3_2_has(self):
        for text in ("[[ ! -v NAME ]]", "declare -A map", "${name^^}", "mapfile -t rows"):
            self.assertRegex(text, NEWER)
        for name in SCRIPTS:
            with self.subTest(name):
                path = ROOT / name
                self.assertNotRegex(path.read_text(), NEWER)
                sp.run([BASH, "-n", path], check=True)

    def lab(self, *command, damage=""):
        """Run the real script with stand-ins for a Mac, Cargo and the packager."""
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            tools = root / "bin"
            for folder in (tools, root / "scripts", root / "helpers/cef"):
                folder.mkdir(parents=True)
            source = (ROOT / SCRIPTS[0]).read_text()
            (root / "scripts/desktop-lab.sh").write_text(
                source.replace("if [[ $# -eq 0 ]]; then\n", damage + "if [[ $# -eq 0 ]]; then\n")
            )
            helper = "$last/mellowcef.app/Contents/MacOS"
            for name, body in {
                "uname": "echo Darwin",
                "cargo": "true",
                "python3": f'for last; do case $last in /*) dir=$last;; esac; done; last=$dir; '
                f'mkdir -p "{helper}"; : > "{helper}/mellowcef"; chmod +x "{helper}/mellowcef"',
            }.items():
                (tools / name).write_text(f"#!/bin/sh\n{body}\n")
                (tools / name).chmod(0o755)
            env = {"PATH": f"{tools}:/usr/bin:/bin", "HOME": directory}
            done = sp.run(
                [BASH, root / "scripts/desktop-lab.sh", *command],
                env=env, capture_output=True, text=True,
            )
            self.assertEqual(list((root / "target/cef").glob("mac.*")), [])
            return done

    def test_the_mac_lab_reports_how_its_command_ended(self):
        done = self.lab("sh", "-c", "echo ran")
        self.assertEqual((done.returncode, done.stdout), (0, "ran\n"), done.stderr)
        self.assertEqual(self.lab("sh", "-c", "exit 7").returncode, 7)

    def test_a_script_that_stops_halfway_never_passes(self):
        done = self.lab("echo", "ran", damage="exit 0\n")
        self.assertEqual((done.returncode, done.stdout), (1, ""))


if __name__ == "__main__":
    unittest.main()
