"""Verify the personal Windows ZIP without running any of its programs."""

import hashlib
import re
import runpy
import shutil
import stat
import subprocess
import tempfile
import zipfile
from pathlib import Path

import release_gecko
from release_certificate import fingerprint
from release_desktop import check_distribution

HERE = Path(__file__).resolve().parent
PACKAGE = runpy.run_path(str(HERE / "windows-zip.py"))
DESKTOP, *TOOLS = PACKAGE["EXECUTABLES"]
# CEF checks the primary signer of the bootstrap, our DLL and chrome_elf.
# Keep the signed Microsoft D3D compiler and every Mozilla-supplied PE intact.
COMPILER = "d3dcompiler_47.dll"
UBO = PACKAGE["UBO"]
CHROMIUM = UBO["PREFIX"]
CHROMIUM_FILES = UBO["required_files"](PACKAGE["RUNTIME"])
PUBLISHER = {
    DESKTOP,
    *TOOLS,
    *(
        name for name in CHROMIUM_FILES
        if name.endswith((".exe", ".dll")) and name != CHROMIUM + COMPILER
    ),
}
UPSTREAM = {
    CHROMIUM + COMPILER: PACKAGE["MINIMAL"][COMPILER],
    **{
        f"gecko/{name}": digest
        for digest, name in (
            line.split()
            for line in (HERE / "windows-gecko.sha256").read_text().splitlines()
        )
    },
}
EXPECTED = {
    "Demo.cmd",
    *PACKAGE["EXECUTABLES"],
    *PACKAGE["credits"](),
    *CHROMIUM_FILES,
    *release_gecko.BUILDER["support_files"]("credits"),
    *(
        f"gecko/{name}"
        for name in (release_gecko.HELPER / "windows.files").read_text().splitlines()
    ),
}


def extension_file(name):
    # verify_archive compares the whole folder with the pinned extension.
    path = name.removeprefix(UBO["ADDON"])
    return path != name and re.fullmatch(r"(?:[a-zA-Z0-9_@+-][a-zA-Z0-9_.@+-]*/)*[a-zA-Z0-9_@+-][a-zA-Z0-9_.@+-]*", path)


def check_entries(archive):
    seen = set()
    members = set()
    # Use the exact spelling from our package lists. ZipInfo on Windows
    # normalizes backslashes and strips any text after a NUL in a name.
    for item in archive.infolist():
        name = item.filename
        if (
            item.orig_filename != name
            or name.casefold() in seen
            or stat.S_IFMT(item.external_attr >> 16) not in (0, stat.S_IFREG)
            or item.external_attr & 0x10
            or item.file_size <= 0 and not extension_file(name)
            or Path(name).stem.casefold() in {"aux", "con", "nul", "prn"}
            or (
                name not in EXPECTED
                and not extension_file(name)
                and not re.fullmatch(
                    r"cef-ubo/locales/[a-z]{2,3}(?:-[a-zA-Z0-9]+)?(?:_(?:FEMININE|MASCULINE|NEUTER))?\.pak",
                    name,
                )
            )
        ):
            raise ValueError(f"Unexpected Windows package entry {name!r}.")
        seen.add(name.casefold())
        members.add(name)
    if EXPECTED - members:
        raise ValueError(f"The Windows package is missing {min(EXPECTED - members)}.")
    programs = {name for name in members if name.lower().endswith((".exe", ".dll"))}
    if programs != PUBLISHER | set(UPSTREAM):
        raise ValueError("Check the Windows program list before signing.")
    if archive.read("Demo.cmd") != PACKAGE["DEMO"]:
        raise ValueError("The Windows demo launcher has changed.")


def check_vendor(archive):
    release_gecko.check_zip(archive, "windows-x64")
    for name, expected in UPSTREAM.items():
        with archive.open(name) as stream:
            actual = hashlib.file_digest(stream, "sha256").hexdigest()
        if actual != expected:
            raise ValueError(f"Restore the original copy of {name} before signing.")


def check_chromium(archive):
    desktop = archive.read(DESKTOP)
    if PACKAGE["WEB"] not in desktop:
        raise ValueError("Rebuild both the desktop browser and its CEF helper from this checkout.")
    UBO["verify_archive"](archive, desktop, PACKAGE["RUNTIME"], PACKAGE["WEB"])


def stage(archive, work, build, root, *, unsigned):
    check_entries(archive)
    # Copy only fixed filenames. Never extract paths supplied by the ZIP.
    (work / CHROMIUM).mkdir()
    for name in [DESKTOP, *sorted(PUBLISHER - {DESKTOP})]:
        path = work / name
        with archive.open(name) as source, path.open("xb") as target:
            shutil.copyfileobj(source, target, 1024 * 1024)
        if name == DESKTOP:
            check_distribution(path, "stable", build, root)
    check_chromium(archive)
    UBO["verify_runtime"](archive, PACKAGE["RUNTIME"], unsigned=unsigned)
    check_vendor(archive)


def verify_signature(path, certificate, cas):
    # The tool must verify the binary digest, pin, certificate chains and
    # countersignature. Its exit code alone also permits unstamped files.
    result = subprocess.run(
        [
            "osslsigncode",
            "verify",
            "-CAfile",
            cas,
            "-TSA-CAfile",
            cas,
            "-require-leaf-hash",
            "sha256:" + fingerprint(certificate),
            "-in",
            path,
        ],
        capture_output=True,
        text=True,
        errors="replace",
        timeout=120,
        check=False,
    )
    lines = [" ".join(line.split()) for line in result.stdout.splitlines()]
    if result.returncode or (
        [line for line in lines if line.startswith("Signature Index:")]
        != ["Signature Index: 0 (Primary Signature)"]
        or "Number of verified signatures: 1" not in lines
        or "Signature verification: ok" not in lines
        or "Leaf hash match: ok" not in lines
        or [line for line in lines if line.startswith("Message digest algorithm")]
        != ["Message digest algorithm : SHA256", "Message digest algorithm: SHA256"]
    ):
        raise ValueError(
            f"Check the signature and signing certificate for {path.name}."
        )
    if (
        "Timestamp Server Signature verification: ok" not in lines
        or "Hash Algorithm: sha256" not in lines
    ):
        raise ValueError(f"Add a trusted SHA-256 timestamp to {path.name}.")


def check_stable(path, build, certificate, cas, root):
    if not certificate or not cas:
        raise ValueError(
            "Specify --windows-cert-sha256 and --windows-ca for a stable Windows release."
        )
    fingerprint(certificate)
    if not cas.is_file():
        raise ValueError("Choose a PEM file with trusted signing and timestamp roots.")
    with zipfile.ZipFile(path) as archive, tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        stage(archive, work, build, root, unsigned=False)
        for name in sorted(PUBLISHER):
            verify_signature(work / name, certificate, cas)
