#!/usr/bin/env python3
"""Check that a Linux package has one Chromium, the pinned CEF with our helper.

It also has to carry the filter lists of this checkout.

The library is stripped, so its digest differs from the one in the download.
It does name its own version. File names show none of this.
"""

import json
import re
import sys
import tarfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import blocker_files
import password_package

ROOT = Path(__file__).resolve().parents[1]
WEB = re.search(
    rb'pub const WEB_PROTOCOL: &str = "([a-zA-Z0-9._-]+)"',
    (ROOT / "crates/surface/src/web.rs").read_bytes(),
)[1]
CEF = json.loads((ROOT / "helpers/cef/sdk.json").read_text())["version"].encode()
APP = "Mellow-Next/"
DESKTOP = APP + "mellow-desktop"
CHROMIUM = APP + "cef/"
# The texts that each program of this build contains.
PARTS = {
    DESKTOP: (WEB,),
    CHROMIUM + "mellowcef": (WEB,),
    CHROMIUM + "libcef.so": (CEF,),
}
REQUIRED = {
    *PARTS,
    *(
        CHROMIUM + name
        for name in (
            "CREDITS.html",
            "LICENSE.txt",
            "chrome-sandbox",
            "chrome_100_percent.pak",
            "chrome_200_percent.pak",
            "icudtl.dat",
            "locales/en-US.pak",
            "resources.pak",
            "v8_context_snapshot.bin",
        )
    ),
}


def missing(source, wanted):
    """Return the texts that a large file doesn't contain."""
    missing = set(wanted)
    overlap = max(map(len, missing)) - 1
    tail = b""
    while missing and (chunk := source.read(1024 * 1024)):
        text = tail + chunk
        missing = {name for name in missing if name not in text}
        tail = text[-overlap:]
    return missing


class Chromium:
    """Feed every file of the archive to `read`, in any order."""

    def __init__(self):
        self.names = set()
        self.stale = set()
        self.blocker = {}

    def read(self, name, stream, extra=()):
        self.names.add(name)
        if name in PARTS:
            absent = missing(stream, (*PARTS[name], *extra))
            if absent.intersection(PARTS[name]):
                self.stale.add(name)
            return set(extra) - absent
        if name.startswith(APP + "blocking/"):
            self.blocker[name.removeprefix(APP)] = blocker_files.digest(stream)

    def check(self):
        if any(name.startswith(APP + "cef-ubo/") for name in self.names):
            raise ValueError("The Linux package contains two Chromium runtimes.")
        if absent := REQUIRED - self.names:
            raise ValueError(f"The Chromium folder isn’t complete. {min(absent)} is missing.")
        if self.stale:
            raise ValueError(
                f"{min(self.stale)} isn’t from this build. Build the Linux package again."
            )
        blocker_files.check(self.blocker)


def main(path):
    chromium = Chromium()
    passwords = password_package.Archive("linux")
    desktop = set()
    with tarfile.open(path, "r|gz") as archive:
        for item in archive:
            if passwords.relevant(item.name):
                if not item.isfile() or not item.name.startswith(APP):
                    raise ValueError("Unexpected password helper entry.")
                name = item.name.removeprefix(APP)
                if name == passwords.name and not item.mode & 0o100:
                    raise ValueError("Expected an executable password helper.")
                passwords.read(name, archive.extractfile(item))
            elif item.isfile() and item.name == DESKTOP:
                desktop = chromium.read(item.name, archive.extractfile(item), password_package.desktop_markers())
            elif item.isfile():
                chromium.read(item.name, archive.extractfile(item))
    chromium.check()
    passwords.check(desktop)


if __name__ == "__main__":
    try:
        main(Path(sys.argv[1]))
    except ValueError as error:
        sys.exit(str(error))
