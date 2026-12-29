"""Check the optional Linux Gecko audio build before signing an archive."""

import hashlib
from pathlib import Path

LIBRARY = "gecko/libxul.so"
STAMP = "gecko/mellow-audio.sha256"
PATCH = "credits/gecko/compositor/audio.patch"
LICENSE = "credits/gecko/cubeb-license.txt"
INPUTS = {LIBRARY, STAMP, PATCH, LICENSE}
EMPTY = hashlib.sha256().hexdigest()
SOURCE = Path(__file__).resolve().parents[1] / "helpers/gecko/compositor/audio.patch"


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
