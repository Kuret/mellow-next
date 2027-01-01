"""Check the blocker in Gecko and the optional Linux audio build before signing."""

import hashlib
import io
import json
import runpy
import stat
from pathlib import Path
from zipfile import BadZipFile, ZipFile

LIBRARY = "gecko/libxul.so"
STAMP = "gecko/mellow-audio.sha256"
PATCH = "credits/gecko/compositor/audio.patch"
LICENSE = "credits/gecko/cubeb-license.txt"
BLOCKER = "gecko/browser/omni.ja"
FORMER = {"mellow-ubo.xpi", "ublock-origin-license.txt"}
INPUTS = {LIBRARY, STAMP, PATCH, LICENSE}
EMPTY = hashlib.sha256().hexdigest()
HELPER = Path(__file__).resolve().parents[1] / "helpers/gecko"
SOURCE = HELPER / "compositor/audio.patch"
WASM = (
    HELPER.parent / "blocker-extension/target/wasm32-unknown-unknown/release"
    / "mellow_gecko_blocker.wasm"
)
BUILDER = runpy.run_path(str(HELPER / "build.py"))


def check_blocker(omni, names):
    """Gecko has our blocker built in, and nothing of the former add-on.

    The helper's own build compares every file before it is packaged.
    """
    if any(Path(name).name.casefold() in FORMER for name in names):
        raise ValueError("The Gecko helper still contains the former add-on. Rebuild the helper.")
    try:
        with ZipFile(io.BytesIO(omni or b"")) as archive:
            manifest = json.loads(archive.read("mellow-blocker/manifest.json"))
            program = archive.read("mellow-blocker/blocker.wasm")
    except (BadZipFile, KeyError, ValueError) as error:
        raise ValueError("The Gecko helper is missing its blocker. Rebuild the helper.") from error
    gecko = manifest.get("browser_specific_settings", {}).get("gecko", {})
    if (
        gecko.get("id") != "blocker@mellownext.app"
        or manifest.get("hidden") is not True
        or "webRequestBlocking" not in manifest.get("permissions", ())
        or not program.startswith(b"\0asm")
    ):
        raise ValueError("The Gecko helper has another blocker than ours. Rebuild the helper.")
    # Only the host that built the helper has this file.
    if WASM.is_file() and WASM.read_bytes() != program:
        raise ValueError("The blocker in the Gecko helper is from another build. Rebuild the helper.")


def check_zip(archive, product):
    root, path = "gecko/", BLOCKER
    names = archive.namelist()
    if product.startswith("macos-"):
        # A Mac build can omit the whole optional Gecko helper.
        root = "Mellow Next.app/Contents/" + BUILDER["MAC_RUNTIME"] + "/"
        if not any(Path(name).as_posix().casefold().startswith(root.casefold()) for name in names):
            return
        if root + "MacOS/firefox" not in names:
            raise ValueError("The Mac archive is missing the Gecko executable.")
        path = root + "Resources/browser/omni.ja"
    copies = [
        item for item in archive.infolist()
        if Path(item.filename).as_posix().casefold() == path.casefold()
    ]
    if (
        len(copies) != 1
        or copies[0].filename != path
        or stat.S_IFMT(copies[0].external_attr >> 16) not in (0, stat.S_IFREG)
    ):
        raise ValueError("Expected one browser/omni.ja in the Gecko helper.")
    check_blocker(
        archive.read(copies[0]), [n for n in names if n.casefold().startswith(root.casefold())]
    )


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
