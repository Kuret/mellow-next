#!/usr/bin/env python3
"""Stage a private CEF app from one Mac Cargo build, then sign it locally."""

import json
import plistlib
import shutil
import subprocess as sp
import sys
from pathlib import Path

FRAMEWORK = "Chromium Embedded Framework"
ROLES = ("", "Alerts", "GPU", "Plugin", "Renderer")
IDENTIFIER = "app.mellownext.lab.cef"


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


def stage(directory, framework, binaries):
    root = app(directory, "mellowcef", "", binaries["mellowcef"])
    nested = root / "Contents" / "Frameworks"
    # Match CEF's COPY_MAC_FRAMEWORK macro. Relative links survive the copy
    # into Mellow Next.app, including the sandbox loader in the subprocess.
    bundle = nested / framework.name
    version = bundle / "Versions" / "A"
    shutil.copytree(framework, version, symlinks=True)
    (version.parent / "Current").symlink_to("A")
    for item in (FRAMEWORK, "Libraries", "Resources"):
        (bundle / item).symlink_to(Path("Versions/A") / item)
    if any(
        (version / name).is_symlink() for name in (FRAMEWORK, "Libraries", "Resources")
    ):
        raise ValueError("Expected the flat CEF framework from the Mac SDK.")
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


if __name__ == "__main__":
    sdk, bins = products(sys.stdin)
    sign(stage(Path(sys.argv[1]), sdk, bins))
