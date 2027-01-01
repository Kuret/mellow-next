#!/usr/bin/env python3
"""Move Mellow Next to another build of CEF, the Chromium it ships.

  python3 scripts/cef_sdk.py CRATE_VERSION

This writes helpers/cef/sdk.json and updates the version in helpers/cef. Every
script and the Windows helper read the pins there. See docs/BUILD.md for the
checks that follow.
"""

import argparse
import base64
import hashlib
import json
import re
import subprocess
import sys
import tarfile
import tempfile
import urllib.parse
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
HELPER = ROOT / "helpers/cef"
PINS = HELPER / "sdk.json"
SITE = "https://cef-builds.spotifycdn.com/"
# The Linux scripts also need the sample browser from the client archive.
ARCHIVES = {"linux64": "client", "windows64": "minimal"}
# Profiles can hold local storage and IndexedDB as LevelDB or as SQLite. The
# patched Chromium of early packages wrote SQLite. Chromium has a default for
# each. These values keep both kinds of existing data. Any other value, or
# another place for it, loses the data of some profiles on first open.
SOURCE = "https://chromium.googlesource.com/chromium/src/+/refs/tags"
STORAGE = (
    (
        "components/services/storage/dom_storage/features.cc",
        r"kDomStorageSqliteNewDatabasesStage,\s*&\w+,\s*DomStorageSqliteRolloutStage::(\w+)",
        ("kUseLevelDbForNewDatabases", "kUseSqliteForNewDatabases"),
    ),
    (
        "content/browser/indexed_db/instance/bucket_context.cc",
        r'kIdbSqliteOnDiskRolloutStage,\s*&[\w:]+,\s*(?:"\w+",\s*)?SqliteRolloutStage::(\w+)',
        ("kUseLevelDbForNewStores", "kUseSqliteForNewStores"),
    ),
)
# We don't pin these two. Cargo downloads them on a Mac.
PLATFORMS = (*ARCHIVES, "macosarm64", "macosx64")
# Names of our package, and the same files in the Windows archive.
WINDOWS = {
    "mellowcef.exe": "Release/bootstrap.exe",
    **{
        name: "Release/" + name
        for name in (
            "chrome_elf.dll",
            "d3dcompiler_47.dll",
            "dxcompiler.dll",
            "libcef.dll",
            "v8_context_snapshot.bin",
            "vk_swiftshader.dll",
            "vk_swiftshader_icd.json",
            "vulkan-1.dll",
        )
    },
    **{
        name: "Resources/" + name
        for name in (
            "chrome_100_percent.pak",
            "chrome_200_percent.pak",
            "icudtl.dat",
            "resources.pak",
        )
    },
    "CREDITS.html": "CREDITS.html",
    "LICENSE.txt": "LICENSE.txt",
}
LOCALES = "locales/*"


def pins():
    return json.loads(PINS.read_text())


def locales_digest(files):
    """One digest for all languages: each name and the digest of its contents."""
    tree = hashlib.sha256()
    for name, digest in sorted(files.items()):
        tree.update(name.encode() + b"\0" + bytes.fromhex(digest))
    return tree.hexdigest()


def crate_build(version, lock):
    """The CEF version that the locked crate is made for."""
    found = re.findall(r'name = "cef"\nversion = "([0-9.]+)\+([0-9.]+)"', lock)
    if len(found) != 1 or found[0][0] != version:
        raise ValueError(f"Cargo.lock has no single cef crate {version}.")
    return found[0][1]


def choose(index, cef):
    """Find the one stable build that exists on every platform we ship."""
    builds = []
    for platform in PLATFORMS:
        matching = [
            item for item in index[platform]["versions"]
            if item["cef_version"].split("+")[0] == cef and item["channel"] == "stable"
        ]
        if len(matching) != 1:
            raise ValueError(f"CEF {cef} has no single stable build for {platform}.")
        builds.append(matching[0])
    if len({build["cef_version"] for build in builds}) != 1:
        raise ValueError(f"The platforms have different builds of CEF {cef}.")
    chosen = {}
    for platform, build in zip(ARCHIVES, builds, strict=False):
        [file] = [f for f in build["files"] if f["type"] == ARCHIVES[platform]]
        chosen[platform] = {"name": file["name"], "sha1": file["sha1"]}
    return builds[0]["cef_version"], chosen


def chromium_source(version, path):
    url = f"{SOURCE}/{version}/{path}?format=TEXT"
    with urllib.request.urlopen(url, timeout=60) as source:
        return base64.b64decode(source.read()).decode()


def check_storage(version, read=chromium_source):
    """Stop before a Chromium that drops the site data of existing profiles."""
    for path, pattern, safe in STORAGE:
        stages = re.findall(pattern, read(version, path))
        if len(stages) != 1 or stages[0] not in safe:
            raise ValueError(
                f"Chromium {version} may drop local storage or IndexedDB of existing profiles. "
                f"Read {path} at that version and docs/BUILD.md before you continue."
            )


def download(name, sha1, folder):
    url = SITE + urllib.parse.quote(name)
    path = folder / name
    digests = hashlib.sha1(usedforsecurity=False), hashlib.sha256()
    with urllib.request.urlopen(url, timeout=60) as source, path.open("xb") as target:
        while chunk := source.read(1 << 20):
            target.write(chunk)
            for digest in digests:
                digest.update(chunk)
    if digests[0].hexdigest() != sha1:
        raise ValueError(f"{name} differs from the CEF index.")
    return path, {"url": url, "sha256": digests[1].hexdigest()}


def windows_files(path):
    """Read the digests and the version record of the sandbox bootstrap."""
    wanted = {original: name for name, original in WINDOWS.items()}
    files, languages, header = {}, {}, ""
    with tarfile.open(path, "r|*") as archive:
        for item in archive:
            name = item.name.partition("/")[2]
            if not item.isfile():
                continue
            if name in wanted:
                digest = hashlib.file_digest(archive.extractfile(item), "sha256")
                files[wanted[name]] = digest.hexdigest()
            elif name.startswith("Resources/locales/") and name.endswith(".pak"):
                digest = hashlib.file_digest(archive.extractfile(item), "sha256")
                languages[name.removeprefix("Resources/")] = digest.hexdigest()
            elif name == "include/cef_version.h":
                header = archive.extractfile(item).read().decode()
    if missing := WINDOWS.keys() - files.keys():
        raise ValueError(f"The Windows archive has no {min(missing)}.")
    if "locales/en-US.pak" not in languages:
        raise ValueError("The Windows archive has no languages.")
    files[LOCALES] = locales_digest(languages)

    def define(name, pattern):
        found = re.findall(rf"^#define {name} {pattern}$", header, re.M)
        if len(found) != 1:
            raise ValueError(f"The Windows archive has no {name}.")
        return found[0]

    return {
        "commit": int(define("CEF_COMMIT_NUMBER", r"(\d+)")),
        "sandbox": define("CEF_SANDBOX_COMPAT_HASH", r'"([0-9a-f]{16})"'),
        "files": dict(sorted(files.items())),
    }


def write(build, archives, windows):
    data = {"version": build, **archives}
    data["windows64"] |= windows
    PINS.write_text(json.dumps(data, indent=2) + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("crate", help="version of the cef crate, such as 158.1.1")
    args = parser.parse_args()
    if not re.fullmatch(r"\d+\.\d+\.\d+", args.crate):
        parser.error("Choose a released version of the cef crate.")
    manifest = HELPER / "Cargo.toml"
    lock = HELPER / "Cargo.lock"
    before = manifest.read_text(), lock.read_text()
    text, count = re.subn(r'(?m)^(cef = \{ version = ")=[^"]+', rf"\g<1>={args.crate}", before[0])
    if count != 1:
        parser.error("helpers/cef/Cargo.toml has no cef version to change.")
    try:
        manifest.write_text(text)
        # Resolves only what the new version requires. Other crates stay.
        subprocess.run(
            ["cargo", "metadata", "--format-version", "1", "--manifest-path", manifest],
            check=True, stdout=subprocess.DEVNULL,
        )
        with urllib.request.urlopen(SITE + "index.json", timeout=60) as source:
            index = json.load(source)
        build, files = choose(index, crate_build(args.crate, lock.read_text()))
        check_storage(build.partition("+chromium-")[2])
        with tempfile.TemporaryDirectory(dir="/var/tmp") as folder:
            paths, archives = {}, {}
            for platform, file in files.items():
                print("Downloading", file["name"], flush=True)
                paths[platform], archives[platform] = download(**file, folder=Path(folder))
            write(build, archives, windows_files(paths["windows64"]))
    except BaseException:
        manifest.write_text(before[0])
        lock.write_text(before[1])
        raise
    print(f"Mellow Next now uses CEF {build}.")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(f"CEF was not changed. {error}")
