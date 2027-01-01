"""Checks the offline Ladybird lab archive before signing."""

import hashlib
import json
import subprocess
import sys
import tarfile
from pathlib import Path

import release_gecko

PRODUCT = "ladybird-linux-x64"
ROOT = Path(__file__).resolve().parents[1]
# Include directories as well as file names, so a dropped profile, extra
# interpreter or missing sandbox component requires a deliberate review.
# In a reviewed extracted Mellow-Ladybird directory:
# find . -mindepth 1 -type f -printf '%P\0' -o -type d -printf '%P/\0' | LC_ALL=C sort -z | sha256sum
INVENTORIES = {
    # Mozilla artifacts.
    "b79ba5f58b1e5ea943bbd64d6701fb1d704990d0a7ce87458b044048dc04ef27",
    # Linux source build. This adds the Gecko audio patch, license and
    # stamp. There are no Mozilla binary signatures or crash reporters.
    "611880319b89178e7301c08d4a775e0b88c7615186832390f159b3948b64a6bb",
}
LIMIT = 2 * 1024**3


def pinned_files():
    helper = ROOT / "helpers/ladybird"
    pins = helper / "pins.json"
    ublock = json.loads(pins.read_bytes())["ublock"]["sha256"]
    sources = {
        "Mellow-Ladybird": ROOT / "scripts/ladybird-launch.sh",
        "scripts/ladybird-sandbox.sh": ROOT / "scripts/ladybird-sandbox.sh",
        "scripts/ladybird_site.py": ROOT / "scripts/ladybird_site.py",
        "example/index.html": helper / "example.html",
        "example/stillwater.jpg": ROOT / "artwork/stillwater.jpg",
        "credits/pins.json": pins,
        "credits/gpui-linux.txt": ROOT / "vendor/gpui_platform_linux/LICENSE-APACHE",
        **{
            f"credits/{kind}-target.patch": helper / f"{kind}-target.patch"
            for kind in ("ime", "file", "download", "edit")
        },
    }
    return {
        "runtime/ublock.xpi": ublock,
        "runtime/gecko/mellow-ubo.xpi": ublock,
        **{
            name: hashlib.sha256(path.read_bytes()).hexdigest()
            for name, path in sources.items()
        },
    }


def helper_digest(source):
    # CMake embeds words.json and target.js verbatim. Check the actual
    # binary, including when packaging a snapshot compiled before the last
    # change to one of them.
    compare = ROOT / "crates/compare/src"
    target = b"%b;\n%b" % (
        (compare / "words.json").read_bytes(),
        (compare / "target.js").read_bytes(),
    )
    digest = hashlib.sha256()
    found = False
    tail = b""
    while chunk := source.read(256 * 1024):
        digest.update(chunk)
        if not found:
            window = tail + chunk
            found = target in window
            tail = window[-len(target):]
    if not target or not found:
        raise ValueError(
            "The Ladybird helper does not contain the current comparison script. "
            "Run scripts/ladybird-lab.sh --snapshot before packaging."
        )
    return digest.hexdigest()


def check_stream(stream, inventories, pinned):
    names = set()
    hashes = {}
    manifest = None
    size = 0
    root = False
    with tarfile.open(fileobj=stream, mode="r|", bufsize=512 * 1024) as archive:
        for item in archive:
            if item.name == "Mellow-Ladybird" and item.isdir():
                if root or item.mode & 0o7022 or item.size:
                    raise ValueError("Check the top-level Ladybird lab directory.")
                root = True
                continue
            prefix = "Mellow-Ladybird/"
            name = item.name.removeprefix(prefix)
            size += item.size
            if (
                name == item.name
                or name in names
                or not name.isprintable()
                or "\\" in name
                or any(not part or part.startswith(".") for part in name.split("/"))
                or not (item.isfile() or item.isdir())
                or item.mode & 0o7022
                or (item.isdir() and item.size)
                or item.size < 0
                or size > LIMIT
                or len(names) >= 2048
            ):
                raise ValueError("Unexpected entry in the Ladybird lab archive.")
            names.add(name)
            if item.isdir():
                continue
            with archive.extractfile(item) as source:
                if name == "SHA256SUMS":
                    if item.size > 512 * 1024:
                        raise ValueError("The Ladybird lab file list is too large.")
                    manifest = source.read()
                elif name == "runtime/ladybird/bin/mellow-ladybird":
                    hashes[name] = helper_digest(source)
                else:
                    hashes[name] = hashlib.file_digest(source, "sha256").hexdigest()
        # A second tar stream must not hide an unreviewed tree.
        padding = archive.fileobj.read(1024 * 1024)
        if len(padding) == 1024 * 1024 or padding.strip(b"\0"):
            raise ValueError("Unexpected data after the Ladybird lab archive.")
    paths = sorted(
        name if name in hashes or name == "SHA256SUMS" else name + "/" for name in names
    )
    digest = hashlib.sha256(b"".join(path.encode() + b"\0" for path in paths))
    if not root or digest.hexdigest() not in inventories:
        raise ValueError(
            "Check the files and folders in the Ladybird lab before signing."
        )
    release_gecko.check_audio(hashes, "runtime/")
    expected = "".join(f"{hashes[name]}  ./{name}\n" for name in sorted(hashes))
    if manifest != expected.encode() or not pinned.items() <= hashes.items():
        raise ValueError("Check the Ladybird lab checksums, launcher and pinned files.")


def check_lab(path):
    with subprocess.Popen(
        ["zstd", "-qdc", "--", path], stdout=subprocess.PIPE
    ) as unpack:
        with unpack.stdout as stream:
            check_stream(stream, INVENTORIES, pinned_files())
        if unpack.wait():
            raise ValueError("Couldn’t read the compressed Ladybird lab archive.")


if __name__ == "__main__":
    try:
        helper_digest(sys.stdin.buffer)
    except ValueError as error:
        sys.exit(str(error))
