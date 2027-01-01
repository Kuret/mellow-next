"""Package the patched Chromium runtime with full uBlock Origin.

Run this with the path of a Windows ZIP that passed every check to record its
runtime: python3 scripts/windows-ubo.py ZIP > scripts/windows-chromium.sha256
"""

import hashlib
import re
import runpy
import sys
from pathlib import Path
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[1]
CEF = runpy.run_path(str(ROOT / "helpers/cef/experimental/build.py"))
# Same sorted, relative file names and SHA-256 digests as the browser's
# startup check in helpers/cef/src/ubo/package.rs.
TREE = "625de6ccf84bbc8b6755afe08cdcc4a4000aa82ea427703d5dcc29eb8805c29b"
PREFIX = "cef-ubo/"
ADDON = PREFIX + "mellow-ublock/"
EXPORTS = (b"cef_mellow_blocker_status_v2", b"cef_mellow_background_v1")
# crates/host/src/lib.rs compiles this in with the bundled-ubo feature.
MARKER = b"mellow-chromium/bundled-ubo/1"
NOTICES = {
    "NOTICE.txt": "WINDOWS-NOTICE.txt",
    "ublock-origin.patch": "ublock-origin.patch",
    "args.gn": "args.gn",
    "sources.json": "sources.json",
    "windows-sources.json": "windows-sources.json",
    "windows.py.txt": "windows.py",
    "windows_toolchain.py.txt": "windows_toolchain.py",
    "build.py.txt": "build.py",
}


def runtime(names):
    # The Linux-hosted V8 generator emits the portable startup snapshot.
    return (set(names) - {"v8_context_snapshot.bin"}) | {
        "snapshot_blob.bin", "libEGL.dll", "libGLESv2.dll"
    }


def runtime_digests(package, names):
    """Hash what the Chromium build made. Mellow's own helper comes later."""
    def digest(name):
        with package.open(name) as source:
            return hashlib.file_digest(source, "sha256")

    ours = {"mellowcef.dll", "mellowcef.exe.manifest"}
    result = {name: digest(PREFIX + name).hexdigest() for name in sorted(runtime(names) - ours)}
    locales = hashlib.sha256()
    for name in sorted(n for n in package.namelist() if n.startswith(PREFIX + "locales/")):
        locales.update(name.encode() + b"\0" + digest(name).digest())
    return result | {"locales/*": locales.hexdigest()}


def verify_runtime(package, names, *, unsigned):
    """Accept only the runtime that we tested. Signing changes its programs."""
    lines = (ROOT / "scripts/windows-chromium.sha256").read_text().splitlines()
    pinned = {name: digest for digest, name in (line.split() for line in lines)}
    actual = runtime_digests(package, names)
    if pinned.keys() != actual.keys():
        raise ValueError("Record the digests of this Chromium build before signing.")
    for name, digest in actual.items():
        if digest != pinned[name] and (unsigned or not name.endswith((".exe", ".dll"))):
            raise ValueError(f"{name} differs from the Chromium build that we tested.")


def enabled(desktop):
    return MARKER in desktop


def helper_matches(binary, web):
    return all(name in binary for name in (*EXPORTS, web, b"RunWinMain"))


def package_files(work, helper, manifest, names, web):
    CEF["verify_prepared"](work)
    source = work / "src"
    output = source / "out/Windows"
    CEF["verify_windows"](output)
    if not helper_matches(helper.read_bytes(), web):
        raise ValueError("Rebuild the Windows helper with full uBlock Origin.")
    credits = output / "gen/components/resources/about_credits.html"
    if credits.stat().st_size < 100_000 or b"sample credits page" in credits.read_bytes():
        raise ValueError("Rebuild CEF with generate_about_credits enabled.")
    files = {name: output / name for name in runtime(names)}
    files.update({
        "mellowcef.exe": output / "bootstrap.exe",
        "mellowcef.exe.manifest": manifest,
        "mellowcef.dll": helper,
        "LICENSE.txt": source / "cef/LICENSE.txt",
        "Chromium-LICENSE.txt": source / "LICENSE",
        "CREDITS.html": credits,
    })
    files.update({name: CEF["HERE"] / original for name, original in NOTICES.items()})
    for path in (output / "locales").glob("*.pak"):
        files["locales/" + path.name] = path
    if "locales/en-US.pak" not in files:
        raise ValueError("The CEF locale files are missing.")
    return {PREFIX + name: path for name, path in files.items()}


def extension(work, archive):
    pinned = CEF["EXTENSION"]
    if archive is None:
        archive = CEF["download"](work / "cache", pinned)
    CEF["verify"](archive, pinned["sha256"])
    return archive


def write_extension(output, archive):
    # Verify the original ZIP above. Copy only its file contents, including
    # the intentional zero-byte web_accessible_resources/empty response.
    with ZipFile(archive) as source:
        for entry in source.infolist():
            if entry.is_dir():
                continue
            root, _, name = entry.filename.partition("/")
            if root != "uBlock0.chromium" or not name or ".." in name.split("/"):
                raise ValueError("Unexpected uBlock Origin file name.")
            output.writestr(ADDON + name, source.read(entry))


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


def required_files(names):
    return {PREFIX + name for name in runtime(names) | set(NOTICES) | {
        "LICENSE.txt", "Chromium-LICENSE.txt", "CREDITS.html", "locales/en-US.pak",
    }}


def verify_archive(package, desktop, names, web):
    files = {n for n in package.namelist() if n.casefold().startswith(PREFIX)}
    stock = any(n.casefold().startswith("cef/") for n in package.namelist())
    if files and stock:
        raise ValueError("The Windows ZIP contains two Chromium runtimes.")
    if not files and not enabled(desktop):
        return
    required = required_files(names)
    if not enabled(desktop) or not required <= files or any(
        not package.getinfo(name).file_size for name in required
    ):
        raise ValueError("The Windows ZIP is missing part of Chromium with uBlock Origin.")
    if not helper_matches(package.read(PREFIX + "mellowcef.dll"), web):
        raise ValueError("Rebuild the Windows helper with full uBlock Origin.")
    with package.open(PREFIX + "libcef.dll") as library:
        if missing(library, EXPORTS):
            raise ValueError("Use the patched CEF build with uBlock Origin support.")
    tree = hashlib.sha256()
    for path in sorted(files - required):
        if re.fullmatch(
            r"cef-ubo/locales/[a-zA-Z0-9-]+(?:_(?:FEMININE|MASCULINE|NEUTER))?\.pak",
            path,
        ):
            continue
        if not path.startswith(ADDON):
            raise ValueError("Unexpected file in the Chromium folder.")
        tree.update(path.removeprefix(ADDON).encode("ascii") + b"\0")
        with package.open(path) as source:
            tree.update(hashlib.file_digest(source, "sha256").digest())
    if tree.hexdigest() != TREE:
        raise ValueError("The uBlock Origin files don’t match the pinned Chromium extension.")


if __name__ == "__main__":
    with ZipFile(sys.argv[1]) as tested:
        names = runpy.run_path(str(ROOT / "scripts/windows-zip.py"))["RUNTIME"]
        for name, value in runtime_digests(tested, names).items():
            print(value, name)
