import io
import runpy
import subprocess
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path
from zipfile import ZipFile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import cef_fixture

SCRIPT = Path(__file__).resolve().parents[1] / "prepare-personal.sh"
WINDOWS = SCRIPT.with_name("windows-zip.py")
# Run only the package checks, without the Android tools or a trial folder.
CHECKS = SCRIPT.read_text().split("<<'PY'\n", 1)[1].split("\nPY\n", 1)[0]
TRIAL = b"https://trial.invalid"
PACKAGE = runpy.run_path(str(WINDOWS))
WEB = PACKAGE["WEB"]
CHROMIUM, PINS = cef_fixture.windows(PACKAGE)
CHROMIUM |= cef_fixture.blocker()
LINUX = cef_fixture.linux(runpy.run_path(str(SCRIPT.with_name("release_linux.py"))))
VANILLA = WEB + b" desktop "
DESKTOP = VANILLA + WEB + b"-ladybird-session-2 " + WEB + b"-ladybird-view-2"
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
            f"CHROMIUM.update({PINS!r})\n"
        )
        self.stage = root / "stage"
        self.stage.mkdir()
        self.trial = root / "target"
        self.trial.write_bytes(TRIAL)
        relay = ["mellow-relay", "mellow-rescue", "mellow-sync", "PERSONAL-SYNC.md"]
        browser = ["Mellow-Next", *LINUX, "gecko/firefox"]
        for app, names in (("Mellow-Next", relay + browser), ("Mellow-Next-Relay", relay)):
            with tarfile.open(self.stage / (app + "-Linux-x64.tar.gz"), "w:gz") as package:
                for name in names:
                    item = tarfile.TarInfo(f"{app}/{name}")
                    data = LINUX.get(name, b"") if app == "Mellow-Next" else b""
                    item.size = len(data)
                    package.addfile(item, io.BytesIO(data))

    def check(self, extra, desktop=VANILLA, skip=""):
        files = {
            "mellow-desktop.exe": desktop,
            "Demo.cmd": b"demo",
            "gecko/firefox.exe": b"gecko",
            **CHROMIUM,
            **extra,
        }
        files.pop(skip, None)
        with ZipFile(self.stage / "Mellow-Next-Personal-Windows.zip", "w") as package:
            for name, data in files.items():
                package.writestr(name, data)
        return subprocess.run(
            [sys.executable, "-I", "-c", CHECKS, str(self.stage), str(self.trial), str(self.windows)],
            check=False,
            capture_output=True,
            text=True,
        )

    def rejects(self, message, extra, desktop=DESKTOP, skip=""):
        result = self.check(extra, desktop, skip)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn(message, result.stderr)

    def test_accepts_vanilla_and_ladybird_packages(self):
        for extra, desktop in (({}, VANILLA), ({}, DESKTOP), (PAIR, DESKTOP)):
            with self.subTest(extra=list(extra), desktop=desktop):
                result = self.check(extra, desktop)
                self.assertEqual(result.returncode, 0, result.stderr)

    def test_downloads_exclude_local_password_helpers(self):
        self.rejects("mellow-passwords", {"Mellow-Passwords.exe": b"local"})
        path = self.stage / "Mellow-Next-Linux-x64.tar.gz"
        with tarfile.open(path) as archive:
            names = archive.getnames()
        with tarfile.open(path, "w:gz") as archive:
            for name in [*names, "Mellow-Next/mellow-passwords"]:
                archive.addfile(tarfile.TarInfo(name))
        self.rejects("mellow-passwords", {})

    def test_ladybird_needs_both_files(self):
        for name, data in PAIR.items():
            with self.subTest(name=name):
                self.rejects("missing files", {name: data})

    def test_requires_one_complete_chromium_runtime(self):
        self.rejects("missing files", PAIR, skip="cef/mellowcef.dll")
        self.rejects("missing cef/libcef.dll", PAIR, skip="cef/libcef.dll")
        self.rejects("Rebuild", PAIR, desktop=b"earlier protocol")
        self.rejects("minimal distribution", {**PAIR, "cef/libcef.dll": b"another build"})
        self.rejects("two Chromium runtimes", {**PAIR, "cef-ubo/mellowcef.dll": b"patched"})

    def test_linux_ships_one_chromium_runtime(self):
        path = self.stage / "Mellow-Next-Linux-x64.tar.gz"
        with tarfile.open(path) as package:
            names = package.getnames()
        with tarfile.open(path, "w:gz") as package:
            for name in [*names, "Mellow-Next/cef-ubo/mellowcef"]:
                package.addfile(tarfile.TarInfo(name), io.BytesIO())
        self.rejects("two Chromium runtimes", {})

    def test_linux_chromium_parts_come_from_one_build(self):
        path = self.stage / "Mellow-Next-Linux-x64.tar.gz"
        for stock in ("mellow-desktop", "cef/mellowcef", "cef/libcef.so"):
            with tarfile.open(path, "w:gz") as package:
                for name in (
                    "Mellow-Next", "gecko/firefox", "mellow-relay",
                    "mellow-rescue", "mellow-sync", "PERSONAL-SYNC.md", *LINUX,
                ):
                    data = b"stock" if name == stock else LINUX.get(name, b"")
                    item = tarfile.TarInfo("Mellow-Next/" + name)
                    item.size = len(data)
                    package.addfile(item, io.BytesIO(data))
            with self.subTest(stock):
                self.rejects(stock, {})

    def test_ladybird_needs_matching_programs(self):
        for desktop in (VANILLA, VANILLA + b"ladybird-view-2", VANILLA + b"ladybird-session-2"):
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
