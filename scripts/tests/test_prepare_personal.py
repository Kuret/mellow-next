import io
import runpy
import subprocess
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path
from zipfile import ZipFile

SCRIPT = Path(__file__).resolve().parents[1] / "prepare-personal.sh"
WINDOWS = SCRIPT.with_name("windows-zip.py")
# Run only the package checks, without the Android tools or a trial folder.
CHECKS = SCRIPT.read_text().split("<<'PY'\n", 1)[1].split("\nPY\n", 1)[0]
TRIAL = b"https://trial.invalid"
WEB = runpy.run_path(str(WINDOWS))["WEB"]
DESKTOP = WEB + b"-ladybird-session-2 " + WEB + b"-ladybird-view-2"
PAIR = {
    "ladybird/bin/ladybird.exe": b"browser",
    "mellow-ladybird-browser.exe": DESKTOP,
}


class PreparePersonal(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        root = Path(directory.name)
        # Keep the real package verifier, with just one tiny runtime file.
        self.windows = root / "windows.py"
        self.windows.write_text(
            "import runpy, hashlib\n"
            f"globals().update(runpy.run_path({str(WINDOWS)!r}))\n"
            "LADYBIRD['RUNTIME'].clear()\n"
            "LADYBIRD['RUNTIME']['bin/ladybird.exe'] = hashlib.sha256(b'browser').hexdigest()\n"
        )
        self.stage = root / "stage"
        self.stage.mkdir()
        self.trial = root / "target"
        self.trial.write_bytes(TRIAL)
        relay = ["mellow-relay", "mellow-rescue", "mellow-sync", "PERSONAL-SYNC.md"]
        browser = ["Mellow-Next", "mellow-desktop", "cef/mellowcef", "gecko/firefox", "ublock.xpi"]
        for app, names in (("Mellow-Next", relay + browser), ("Mellow-Next-Relay", relay)):
            with tarfile.open(self.stage / (app + "-Linux-x64.tar.gz"), "w:gz") as package:
                for name in names:
                    item = tarfile.TarInfo(f"{app}/{name}")
                    package.addfile(item, io.BytesIO())

    def check(self, extra, desktop=b"vanilla"):
        files = {
            "mellow-desktop.exe": desktop,
            "Demo.cmd": b"demo",
            "cef/mellowcef.dll": b"cef",
            "gecko/firefox.exe": b"gecko",
            **extra,
        }
        with ZipFile(self.stage / "Mellow-Next-Personal-Windows.zip", "w") as package:
            for name, data in files.items():
                package.writestr(name, data)
        return subprocess.run(
            [sys.executable, "-I", "-c", CHECKS, str(self.stage), str(self.trial), str(self.windows)],
            check=False,
            capture_output=True,
            text=True,
        )

    def rejects(self, message, extra, desktop=DESKTOP):
        result = self.check(extra, desktop)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn(message, result.stderr)

    def test_accepts_vanilla_and_ladybird_packages(self):
        for extra, desktop in (({}, b"vanilla"), ({}, DESKTOP), (PAIR, DESKTOP)):
            with self.subTest(extra=list(extra), desktop=desktop):
                result = self.check(extra, desktop)
                self.assertEqual(result.returncode, 0, result.stderr)

    def test_ladybird_needs_both_files(self):
        for name, data in PAIR.items():
            with self.subTest(name=name):
                self.rejects("missing files", {name: data})

    def test_refuses_partial_chromium_ubo_even_if_ladybird_works(self):
        dual = DESKTOP + b"-ubo-compare MELLOW_CEF_UBO"
        self.rejects("missing part of Chromium", PAIR, dual)
        self.rejects("missing part of Chromium", {**PAIR, "cef-ubo/mellowcef.dll": b"dll"})
        self.rejects("missing part of Chromium", {**PAIR, "CEF-UBO/libcef.dll": b"dll"}, dual)

    def test_ladybird_needs_matching_programs(self):
        for desktop in (b"vanilla", b"ladybird-view-2", b"ladybird-session-2"):
            with self.subTest(desktop=desktop):
                self.rejects("Rebuild", PAIR, desktop)
        self.rejects("Rebuild", {**PAIR, "mellow-ladybird-browser.exe": b"other"})

    def test_rejects_mismatched_launchers_or_case_aliases(self):
        self.rejects("intact", {**PAIR, "Try-Ladybird.cmd": b"start"})
        self.rejects("intact", {**PAIR, "try-ladybird.cmd": b"start"})
        self.rejects("intact", {"try-ladybird.cmd": b"start"})
        self.rejects("intact", {**PAIR, "Ladybird/bin/Ladybird.exe": b"other"})
        self.rejects("missing files", {**PAIR, "ladybird/bin/extra.dll": b"extra"})
        self.rejects("doesn’t match", {**PAIR, "ladybird/bin/ladybird.exe": b"changed"})

    def test_rejects_a_helper_with_the_trial_address(self):
        helper = PAIR["mellow-ladybird-browser.exe"] + TRIAL
        self.rejects("without a trial address", {**PAIR, "mellow-ladybird-browser.exe": helper})

    def test_leaves_the_official_driver_out(self):
        for name in ("ladybird-driver.exe", "bin/Ladybird-Driver.exe"):
            for pair in ({}, PAIR):
                with self.subTest(name=name, runtime=bool(pair)):
                    self.rejects("unexpected files", {**pair, name: b"driver"})


if __name__ == "__main__":
    unittest.main()
