#!/usr/bin/env python3
"""Stage a private CEF app from one Mac Cargo build, then sign it locally.

With --ubo-work, the app gets the patched Chromium runtime and uBlock Origin.
Without it, the app runs stock CEF with Mellow's built-in blocker.
"""

import argparse
import hashlib
import json
import plistlib
import runpy
import shutil
import subprocess as sp
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
UBO = runpy.run_path(str(ROOT / "scripts/windows-ubo.py"))
MACHO = runpy.run_path(str(ROOT / "scripts/macho.py"))

FRAMEWORK = "Chromium Embedded Framework"
ROLES = ("", "Alerts", "GPU", "Plugin", "Renderer")
IDENTIFIER = "app.mellownext.lab.cef"
# Chromium allows the extension only at this path. See macos.patch.
ADDON = "Resources/mellow-ublock"
NOTICES = {
    "NOTICE.txt": "MACOS-NOTICE.txt",
    "ublock-origin.patch": "ublock-origin.patch",
    "macos.patch": "macos.patch",
    "sources.json": "sources.json",
    "macos-sources.json": "macos-sources.json",
    "macos.py.txt": "macos.py",
    "build.py.txt": "build.py",
}
MIXED = "The Mac app mixes parts of stock Chromium and Chromium with uBlock Origin."


def products(messages):
    """Use Cargo's resolved paths, even with multiple SDKs in CEF_PATH."""
    frameworks = set()
    binaries = {}
    finished = False
    for line in messages:
        msg = json.loads(line)
        if (
            msg["reason"] == "build-script-executed"
            and "#cef-dll-sys@" in msg["package_id"]
        ):
            for path in msg["linked_paths"]:
                if path.startswith("native="):
                    library = Path(path[7:]) / (FRAMEWORK + ".framework")
                    if library.is_dir():
                        frameworks.add(library)
        if msg["reason"] == "compiler-artifact" and msg.get("executable"):
            binaries[msg["target"]["name"]] = Path(msg["executable"])
        if msg["reason"] == "build-finished":
            finished = msg["success"]
    if (
        not finished
        or len(frameworks) != 1
        or binaries.keys() != {"mellowcef", "mellowcef_helper"}
    ):
        raise ValueError(
            "Expected both CEF binaries and one framework from a successful Mac build."
        )
    return frameworks.pop(), binaries


def app(directory, name, suffix, binary):
    root = directory / (name + ".app")
    contents = root / "Contents"
    (contents / "MacOS").mkdir(parents=True)
    shutil.copy2(binary, contents / "MacOS" / name)
    # Each tab owns a separate CEF app. Only the GPUI window belongs in the Dock.
    plist = {
        "CFBundleDevelopmentRegion": "en",
        "CFBundleDisplayName": name,
        "CFBundleExecutable": name,
        "CFBundleIdentifier": IDENTIFIER + suffix,
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleName": name,
        "CFBundlePackageType": "APPL",
        "CFBundleVersion": "1",
        "CFBundleShortVersionString": "0.1.0",
        "LSEnvironment": {"MallocNanoZone": "0"},
        "LSFileQuarantineEnabled": True,
        "LSMinimumSystemVersion": "14.0",
        "LSUIElement": True,
        "NSSupportsAutomaticGraphicsSwitching": True,
    }
    (contents / "Info.plist").write_bytes(plistlib.dumps(plist))
    return root


def helper_has_ublock(binary):
    return all(name in binary for name in UBO["EXPORTS"])


def extension_digest(files):
    """Hash relative names and contents, as helpers/cef/src/ubo/package.rs does."""
    tree = hashlib.sha256()
    for name, body in sorted(files.items()):
        tree.update(name.encode("ascii") + b"\0" + hashlib.sha256(body).digest())
    return tree.hexdigest()


def add_extension(root, archive):
    """Unpack the verified ZIP. The signature of the app seals the result."""
    with zipfile.ZipFile(archive) as source:
        files = {
            entry.filename.removeprefix("uBlock0.chromium/"): source.read(entry)
            for entry in source.infolist() if not entry.is_dir()
        }
    if extension_digest(files) != UBO["TREE"]:
        raise ValueError("The uBlock Origin files don’t match the pinned Chromium extension.")
    folder = root / "Contents" / ADDON
    for name, body in files.items():
        path = folder / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(body)
        path.chmod(0o644)
    # The helper refuses files that other users can change.
    for path in [folder, *(p for p in folder.rglob("*") if p.is_dir())]:
        path.chmod(0o755)


def add_notices(root, work, runtime):
    folder = root / "Contents/Resources/Credits"
    folder.mkdir(parents=True)
    source = work / "src"
    credits = runtime / "gen/components/resources/about_credits.html"
    if credits.stat().st_size < 100_000 or b"sample credits page" in credits.read_bytes():
        raise ValueError("Rebuild CEF with generate_about_credits enabled.")
    files = {name: UBO["CEF"]["HERE"] / original for name, original in NOTICES.items()}
    files |= {
        "args.gn": runtime / "args.gn",
        "LICENSE.txt": source / "cef/LICENSE.txt",
        "Chromium-LICENSE.txt": source / "LICENSE",
        "CREDITS.html": credits,
    }
    for name, path in files.items():
        shutil.copyfile(path, folder / name)


def patched_symbols(framework):
    """Which answers the Mellow patches give: both, neither or a mix."""
    wanted = [name.decode() for name in UBO["EXPORTS"]]
    found = MACHO["exports"](framework, ["cef_initialize", *wanted])
    if "cef_initialize" not in found:
        raise ValueError("This is not the CEF framework.")
    return {name in found for name in wanted}


def check_app(root, desktop=None):
    """Every part has to agree on the runtime. Return whether it has uBlock Origin."""
    contents = root / "Contents"
    folder = contents / ADDON
    framework = contents / "Frameworks" / (FRAMEWORK + ".framework") / "Versions/A" / FRAMEWORK
    found = {
        folder.exists(),
        helper_has_ublock((contents / "MacOS/mellowcef").read_bytes()),
        *patched_symbols(framework.read_bytes()),
    }
    if desktop is not None:
        found.add(UBO["enabled"](desktop))
    if len(found) != 1:
        raise ValueError(MIXED)
    if found == {True}:
        paths = [path for path in folder.rglob("*") if not path.is_dir()]
        if folder.is_symlink() or any(path.is_symlink() for path in folder.rglob("*")):
            raise ValueError("Unexpected link in the uBlock Origin folder.")
        files = {path.relative_to(folder).as_posix(): path.read_bytes() for path in paths}
        if extension_digest(files) != UBO["TREE"]:
            raise ValueError("The uBlock Origin files don’t match the pinned Chromium extension.")
    return found.pop()


def stage(directory, framework, binaries, archive=None):
    """Lay out one app. An archive adds the extension to its resources."""
    root = app(directory, "mellowcef", "", binaries["mellowcef"])
    if archive is not None:
        add_extension(root, archive)
    # Our own build has the usual versioned layout. The SDK's copy is flat.
    if (framework / "Versions/A").is_dir():
        framework_name, framework = framework.name, framework / "Versions/A"
    else:
        framework_name = framework.name
    nested = root / "Contents" / "Frameworks"
    # Match CEF's COPY_MAC_FRAMEWORK macro. Relative links survive the copy
    # into Mellow Next.app, including the sandbox loader in the subprocess.
    bundle = nested / framework_name
    version = bundle / "Versions" / "A"
    shutil.copytree(framework, version, symlinks=True)
    (version.parent / "Current").symlink_to("A")
    for item in (FRAMEWORK, "Libraries", "Resources"):
        (bundle / item).symlink_to(Path("Versions/A") / item)
    if any(
        (version / name).is_symlink() for name in (FRAMEWORK, "Libraries", "Resources")
    ):
        raise ValueError("Unexpected layout of the CEF framework.")
    manifest = plistlib.loads((version / "Resources" / "Info.plist").read_bytes())
    if manifest["CFBundleExecutable"] != FRAMEWORK:
        raise ValueError("Unexpected CEF framework executable.")
    libraries = sorted((version / "Libraries").glob("*.dylib"))
    if version / "Libraries" / "libcef_sandbox.dylib" not in libraries:
        raise ValueError("The CEF framework is missing its sandbox library.")
    # Universal binaries are only useful if the embedded framework and all
    # helpers can start in each of the same architectures as the parent.
    parent = binaries["mellowcef"]
    archs = sp.check_output(["lipo", "-archs", parent], text=True).split()
    if not archs or not set(archs) <= {"x86_64", "arm64"}:
        raise ValueError(f"Unknown Mac CEF architecture for {parent}.")
    for path in [version / FRAMEWORK, *libraries, binaries["mellowcef_helper"]]:
        if not path.is_file() or path.is_symlink():
            raise ValueError(f"Expected a regular CEF binary at {path}.")
        for arch in archs:
            sp.run(["lipo", path, "-verify_arch", arch], check=True)

    helpers = []
    for role in ROLES:
        name = "mellowcef Helper" + (f" ({role})" if role else "")
        suffix = ".helper" + ("." + role.lower() if role else "")
        helpers.append(app(nested, name, suffix, binaries["mellowcef_helper"]))
    return [*libraries, bundle, *helpers, root]


def sign(order):
    for item in order:
        sp.run(["codesign", "--force", "--sign", "-", item], check=True)
        sp.run(["codesign", "--verify", "--strict", item], check=True)
    sp.run(["codesign", "--verify", "--deep", "--strict", order[-1]], check=True)


def patched_runtime(work, binary):
    """Find the finished build for the processor of this helper."""
    sys.path.insert(0, str(UBO["CEF"]["HERE"]))
    import macos

    archs = sp.check_output(["lipo", "-archs", binary], text=True).split()
    matching = [name for name, slice_ in macos.ARCHES.items() if archs == [slice_]]
    if not matching:
        raise ValueError("Build the helper for one processor to use the patched Chromium.")
    return macos.verified_runtime(work, matching[0])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, nargs="?")
    parser.add_argument("--ubo-work", type=Path, help="build directory of the patched Chromium")
    parser.add_argument("--ubo-extension", type=Path, help="cached uBlock Origin archive")
    parser.add_argument(
        "--ubo-fixture", action="store_true",
        help="pair the uBlock Origin helper with stock CEF, to test that it refuses to start",
    )
    parser.add_argument("--check", type=Path, help="check the Chromium app inside this Mac app")
    args = parser.parse_args()
    if args.check:
        desktop = (args.check / "Contents/MacOS/mellow-desktop").read_bytes()
        ublock = check_app(args.check / "Contents/Helpers/mellowcef.app", desktop)
        print("Chromium with uBlock Origin" if ublock else "Stock Chromium with the built-in blocker")
        return
    if args.directory is None:
        parser.error("Choose an output directory.")
    framework, bins = products(sys.stdin)
    wanted = args.ubo_work is not None or args.ubo_fixture
    if helper_has_ublock(bins["mellowcef"].read_bytes()) != wanted:
        raise ValueError(MIXED)
    runtime = archive = None
    if args.ubo_work is not None:
        runtime = patched_runtime(args.ubo_work.resolve(), bins["mellowcef"])
        framework = runtime / (FRAMEWORK + ".framework")
    if wanted:
        cache = args.directory if args.ubo_work is None else args.ubo_work
        (cache / "cache").mkdir(exist_ok=True)
        archive = UBO["extension"](cache, args.ubo_extension)
    order = stage(args.directory, framework, bins, archive)
    if runtime is not None:
        add_notices(order[-1], args.ubo_work, runtime)
    if args.ubo_fixture:
        # The test only means something if this framework lacks the patches.
        staged = order[-1] / "Contents/Frameworks" / framework.name / FRAMEWORK
        if patched_symbols(staged.read_bytes()) != {False}:
            raise ValueError("Use the stock CEF framework for this test.")
    else:
        check_app(order[-1])
    sign(order)


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError) as error:
        sys.exit(str(error))
