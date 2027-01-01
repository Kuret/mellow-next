#!/usr/bin/env python3
"""Check that the Chromium parts of a Linux package come from one build.

The browser only insists on uBlock Origin if its own build says so. The helper
and the library need the Mellow patches too. File names show none of this.
"""

import runpy
import sys
import tarfile
from pathlib import Path

PACKAGE = runpy.run_path(str(Path(__file__).resolve().parent / "windows-zip.py"))
UBO = PACKAGE["UBO"]
APP = "Mellow-Next/"
DESKTOP = APP + "mellow-desktop"
PARTS = {
    DESKTOP: (UBO["MARKER"], PACKAGE["WEB"]),
    APP + "cef-ubo/mellowcef": (*UBO["EXPORTS"], PACKAGE["WEB"]),
    APP + "cef-ubo/libcef.so": UBO["EXPORTS"],
}


class Chromium:
    """Feed every file of the archive to `read`, in any order."""

    def __init__(self):
        self.missing = dict.fromkeys(PARTS)

    def read(self, name, stream):
        if name in PARTS:
            self.missing[name] = UBO["missing"](stream, PARTS[name])

    def check(self):
        for name, missing in self.missing.items():
            if missing is None or missing:
                raise ValueError(
                    f"{name} isn’t part of this build of Chromium with uBlock Origin. "
                    "Build the Linux package again."
                )


def main(path):
    """For the packager, which can also make a development build with stock CEF."""
    parts = Chromium()
    with tarfile.open(path, "r|gz") as archive:
        for item in archive:
            if item.isfile():
                parts.read(item.name, archive.extractfile(item))
    patched = any(parts.missing[name] is not None for name in PARTS if name != DESKTOP)
    if not patched and UBO["MARKER"] in (parts.missing[DESKTOP] or ()):
        return
    parts.check()


if __name__ == "__main__":
    try:
        main(Path(sys.argv[1]))
    except ValueError as error:
        sys.exit(str(error))
