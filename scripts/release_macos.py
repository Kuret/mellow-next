"""Check the nested code and release settings of a two-engine Mac browser."""

import hashlib
import json
import plistlib
import runpy
import stat
import struct
import subprocess
import zipfile
from dataclasses import dataclass
from pathlib import Path

import release_gecko
from release_desktop import check_distribution, check_stream

HERE = Path(__file__).resolve().parent
CEF = runpy.run_path(str(HERE / "macos-cef.py"))
APP = "Mellow Next.app"
BUNDLE_ID = "app.mellownext"
DESKTOP = "mellow-desktop"
GECKO = "Helpers/Mellow Gecko.app"
CHROMIUM = "Helpers/mellowcef.app"
PRODUCTS = {"arm64": "macos-arm64", "x86_64": "macos-x64"}
NAMES = json.loads((HERE.parent / "crates/update/products.json").read_text())


@dataclass(frozen=True)
class Code:
    target: Path
    binary: Path
    jit: bool = False


def application(path, executable, jit=False):
    contents = path / "Contents"
    info = plistlib.loads((contents / "Info.plist").read_bytes())
    if info.get("CFBundleExecutable") != executable:
        raise ValueError(f"Check the executable in {path.name}.")
    return Code(path, contents / "MacOS" / executable, jit)


def chromium_code(app):
    nested = app / "Contents/Frameworks"
    name = CEF["FRAMEWORK"]
    framework = nested / (name + ".framework")
    version = framework / "Versions/A"
    for library in ("libcef_sandbox", "libvk_swiftshader", "libvulkan"):
        binary = version / "Libraries" / (library + ".dylib")
        yield Code(binary, binary)
    yield Code(framework, version / name)
    for role in CEF["ROLES"]:
        helper = "mellowcef Helper" + (f" ({role})" if role else "")
        yield application(
            nested / (helper + ".app"), helper, role in ("GPU", "Renderer")
        )
    yield application(app, "mellowcef")


def gecko_code(app):
    runtime = app / "Contents"
    files = (release_gecko.HELPER / "macos.files").read_text().splitlines()
    for name in files:
        binary = runtime / name
        if name.endswith(".dylib") or name in {"MacOS/XUL", "MacOS/crashhelper"}:
            yield Code(binary, binary)
        elif ".app/Contents/MacOS/" in name:
            helper = binary.parents[2]
            yield application(
                helper,
                binary.name,
                jit=helper.name
                in {
                    "gpu-helper.app",
                    "media-plugin-helper.app",
                    "plugin-container.app",
                },
            )
    yield application(app, "firefox", jit=True)


def code(app):
    contents = app / "Contents"
    yield from chromium_code(contents / CHROMIUM)
    yield from gecko_code(contents / GECKO)
    for name in ("mellow-lab", "mellow-relay"):
        binary = contents / "MacOS" / name
        yield Code(binary, binary)
    yield application(app, DESKTOP)


def version(info, build):
    if (
        info.get("CFBundleIdentifier") != BUNDLE_ID
        or info.get("CFBundleExecutable") != DESKTOP
        or info.get("CFBundleVersion") != str(build)
    ):
        raise ValueError("Check the Mac app identifier, executable and build number.")


def inspect_bundle(app, build, root):
    """Check all nested code before signing."""
    app = app.resolve(strict=True)
    if app.name != APP:
        raise ValueError(f"Choose {APP}.")
    contents = app / "Contents"
    version(plistlib.loads((contents / "Info.plist").read_bytes()), build)
    order = list(code(app))
    registered = {unit.binary for unit in order}
    bundles = {unit.target for unit in order if unit.target != unit.binary}
    for path in app.rglob("*"):
        if path.is_symlink():
            link = path.readlink()
            if link.is_absolute() or not path.resolve(strict=True).is_relative_to(app):
                raise ValueError(f"Unexpected link inside the Mac app at {path}.")
        elif (
            path.suffix in {".app", ".framework", ".xpc", ".appex"}
            and path not in bundles
        ):
            raise ValueError(f"Unexpected nested bundle at {path}.")
        elif (
            path.is_file()
            and path not in registered
            and (path.suffix == ".dylib" or path.parent.name == "MacOS")
        ):
            raise ValueError(f"Unexpected executable at {path}.")
    for unit in order:
        if unit.binary.resolve(strict=True) != unit.binary or not unit.binary.is_file():
            raise ValueError(f"Expected a regular executable at {unit.binary}.")
    with (contents / GECKO / "Contents/Resources/mellow-ubo.xpi").open("rb") as stream:
        release_gecko.check_blocker(hashlib.file_digest(stream, "sha256").hexdigest())
    desktop = order[-1].binary
    CEF["check_app"](contents / CHROMIUM, desktop.read_bytes())
    check_distribution(desktop, "stable", build, root)
    arch = subprocess.check_output(["lipo", "-archs", desktop], text=True).strip()
    if arch not in PRODUCTS:
        raise ValueError("Build one Mac package per architecture.")
    for unit in order[:-1]:
        subprocess.run(["lipo", unit.binary, "-verify_arch", arch], check=True)
    return PRODUCTS[arch], order


def check_chromium(archive):
    """Check the nested Chromium app in a ZIP, on a host without Apple's tools."""
    nested = f"{APP}/Contents/{CHROMIUM}/Contents/"
    addon = nested + CEF["ADDON"] + "/"
    files = {
        name.removeprefix(addon): archive.read(name)
        for name in archive.namelist()
        if name.startswith(addon) and not name.endswith("/")
    }
    ublock = CEF["UBO"]["enabled"](archive.read(f"{APP}/Contents/MacOS/{DESKTOP}"))
    helper = CEF["helper_has_ublock"](archive.read(nested + "MacOS/mellowcef"))
    name = CEF["FRAMEWORK"]
    framework = archive.read(f"{nested}Frameworks/{name}.framework/Versions/A/{name}")
    if {ublock, helper, bool(files), *CEF["patched_symbols"](framework)} != {ublock}:
        raise ValueError(CEF["MIXED"])
    if files and CEF["extension_digest"](files) != CEF["UBO"]["TREE"]:
        raise ValueError("The uBlock Origin files don’t match the pinned Chromium extension.")


def check_stable(path, product, build, expected, root):
    # The independent digest is recorded by the trusted Mac after Gatekeeper
    # accepts the extracted release. The metadata host can run on Linux.
    option = f"--{product}-sha256"
    if not expected:
        raise ValueError(f"Supply {option} from the Mac release check.")
    with path.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != expected.lower():
            raise ValueError(
                f"The Mac ZIP differs from the verified release. Check {option}."
            )
    contents = f"{APP}/Contents/"
    desktop = contents + "MacOS/" + DESKTOP
    required = {
        desktop,
        contents + "Info.plist",
        contents + "_CodeSignature/CodeResources",
        contents + GECKO + "/Contents/MacOS/firefox",
        contents + CHROMIUM + "/Contents/MacOS/mellowcef",
    }
    with zipfile.ZipFile(path) as archive:
        for name in required:
            info = archive.getinfo(name)
            if info.file_size < 1 or stat.S_IFMT(info.external_attr >> 16) not in (
                0,
                stat.S_IFREG,
            ):
                raise ValueError(f"Expected a regular file for {name}.")
        version(plistlib.loads(archive.read(contents + "Info.plist")), build)
        # One little-endian 64-bit Mach-O executable per release package.
        cpu = {"macos-arm64": 0x0100000C, "macos-x64": 0x01000007}[product]
        with archive.open(desktop) as stream:
            header = stream.read(16)
            if header[:8] != struct.pack("<II", 0xFEEDFACF, cpu) or header[
                12:
            ] != struct.pack("<I", 2):
                raise ValueError(f"The Mac executable does not match {product}.")
            check_stream(stream, DESKTOP, "stable", build, root)
        check_chromium(archive)
