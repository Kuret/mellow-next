#!/usr/bin/env python3
"""Check the contents of a Windows ZIP and a Linux archive without running them."""

import runpy
import sys
from pathlib import Path
from zipfile import ZipFile

import release_linux

windows, linux = map(Path, sys.argv[1:])
PACKAGE = runpy.run_path(str(Path(__file__).with_name("windows-zip.py")))

try:
    with ZipFile(windows) as archive:
        PACKAGE["verify_chromium"](archive, archive.read("mellow-desktop.exe"))
        PACKAGE["verify_blocker"](archive)
    print("Package check passed.", windows.name)
    release_linux.main(linux)
    print("Package check passed.", linux.name)
except ValueError as error:
    sys.exit(str(error))
