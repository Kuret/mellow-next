"""Check the Gecko extension and optional Linux audio build before signing."""

import hashlib
import runpy
import stat
from pathlib import Path

LIBRARY = "gecko/libxul.so"
STAMP = "gecko/mellow-audio.sha256"
PATCH = "credits/gecko/compositor/audio.patch"
LICENSE = "credits/gecko/cubeb-license.txt"
BLOCKER = "gecko/mellow-ubo.xpi"
INPUTS = {LIBRARY, STAMP, PATCH, LICENSE, BLOCKER}
EMPTY = hashlib.sha256().hexdigest()
HELPER = Path(__file__).resolve().parents[1] / "helpers/gecko"
SOURCE = HELPER / "compositor/audio.patch"
BUILDER = runpy.run_path(str(HELPER / "build.py"))
BLOCKER_SHA256 = BUILDER["FILES"]["ublock.xpi"][1]


def check_blocker(digest):
    if digest != BLOCKER_SHA256:
        raise ValueError("The Gecko helper needs the pinned, signed copy of uBlock Origin. Rebuild the helper.")


def check_zip(archive, product):
    path = BLOCKER
    if product.startswith("macos-"):
        # A Mac build can omit the whole optional Gecko helper.
        root = "Mellow Next.app/Contents/" + BUILDER["MAC_RUNTIME"] + "/"
        names = archive.namelist()
        if not any(Path(name).as_posix().casefold().startswith(root.casefold()) for name in names):
            return
        if root + "MacOS/firefox" not in names:
            raise ValueError("The Mac archive is missing the Gecko executable.")
        path = root + "Resources/mellow-ubo.xpi"
    copies = [
        item for item in archive.infolist()
        if Path(item.filename).as_posix().casefold() == path.casefold()
    ]
    if (
        len(copies) != 1
        or copies[0].filename != path
        or stat.S_IFMT(copies[0].external_attr >> 16) not in (0, stat.S_IFREG)
    ):
        raise ValueError("Expected one uBlock Origin package in the Gecko helper.")
    with archive.open(copies[0]) as source:
        check_blocker(hashlib.file_digest(source, "sha256").hexdigest())


def check_audio(hashes, runtime=""):
    """Match the stamp and source patch. The signing key authenticates the package."""
    if runtime + STAMP not in hashes and PATCH not in hashes and LICENSE not in hashes:
        return
    library = hashes.get(runtime + LIBRARY)
    if (
        library in (None, EMPTY)
        or hashes.get(runtime + STAMP)
        != hashlib.sha256(f"{library}\n".encode()).hexdigest()
        or hashes.get(PATCH) != hashlib.sha256(SOURCE.read_bytes()).hexdigest()
        or hashes.get(LICENSE) in (None, EMPTY)
    ):
        raise ValueError(
            "Check the Linux Gecko audio build, its stamp, patch and cubeb license before signing."
        )
