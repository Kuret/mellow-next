#!/usr/bin/env python3
"""Prepare a Developer ID app for notarization or finish an accepted Mac release."""

import argparse
import hashlib
import os
import plistlib
import re
import subprocess
import sys
import tempfile
from pathlib import Path

from release_macos import APP, NAMES, inspect_bundle

JIT = {"com.apple.security.cs.allow-jit": True}


def run(*command):
    subprocess.run(command, check=True)


def requirement(team):
    if not re.fullmatch(r"[A-Z0-9]{10}", team):
        raise ValueError(
            "Use the ten-character Team ID for the Developer ID certificate."
        )
    return (
        "=anchor apple generic"
        " and certificate 1[field.1.2.840.113635.100.6.2.6] exists"
        " and certificate leaf[field.1.2.840.113635.100.6.1.13] exists"
        f' and certificate leaf[subject.OU] = "{team}"'
    )


def sign(order, identity, team):
    requirement(team)
    if not identity.startswith("Developer ID Application: ") or not identity.endswith(
        f" ({team})"
    ):
        raise ValueError("Choose a Developer ID Application certificate for this team.")
    with tempfile.TemporaryDirectory() as tmp:
        entitlements = Path(tmp) / "jit.plist"
        entitlements.write_bytes(plistlib.dumps(JIT))
        for unit in order:
            permissions = ["--entitlements", entitlements] if unit.jit else []
            run(
                "codesign",
                "--force",
                "--sign",
                identity,
                "--timestamp",
                "--options",
                "runtime",
                *permissions,
                unit.target,
            )


def verify(order, team):
    rule = requirement(team)
    for unit in order:
        run(
            "codesign",
            "--verify",
            "--strict",
            "--all-architectures",
            "-R",
            rule,
            unit.target,
        )
        if unit.target.suffix == ".app":
            value = subprocess.check_output(
                ["codesign", "--display", "--entitlements", "-", "--xml", unit.target]
            )
            granted = plistlib.loads(value) if value.strip() else {}
            if granted != (JIT if unit.jit else {}):
                raise ValueError(
                    f"Check the signed entitlements on {unit.target.name}."
                )
    run(
        "codesign",
        "--verify",
        "--deep",
        "--strict",
        "--all-architectures",
        order[-1].target,
    )


def archive(app, output):
    run("ditto", "-c", "-k", "--sequesterRsrc", "--keepParent", app, output)


def prepare(source, directory, team, identity, build, root):
    if (
        source.name != APP
        or source.is_symlink()
        or source.resolve() in directory.resolve().parents
    ):
        raise ValueError(f"Choose a fresh {APP} and a separate staging directory.")
    run("codesign", "--verify", "--deep", "--strict", source)
    directory.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=directory.parent) as tmp:
        new = Path(tmp) / "release"
        new.mkdir()
        app = new / APP
        run("ditto", source, app)
        plist = app / "Contents/Info.plist"
        if plist.resolve() != plist.absolute():
            raise ValueError("The Mac app needs a regular Info.plist.")
        info = plistlib.loads(plist.read_bytes())
        info["CFBundleVersion"] = str(build)
        plist.write_bytes(plistlib.dumps(info))
        _, order = inspect_bundle(app, build, root)
        sign(order, identity, team)
        verify(order, team)
        archive(app, new / "For-notarization.zip")
        if directory.exists() or directory.is_symlink():
            raise ValueError("Choose a new private staging directory.")
        new.rename(directory)
    return directory / "For-notarization.zip"


def finish(directory, team, build, root):
    app = directory / APP
    product, order = inspect_bundle(app, build, root)
    output = directory / NAMES[product]
    if output.exists() or output.is_symlink():
        raise ValueError("The release ZIP already exists.")
    verify(order, team)
    run("xcrun", "stapler", "staple", app)
    with tempfile.TemporaryDirectory(dir=directory) as tmp:
        package = Path(tmp) / "product.zip"
        archive(app, package)
        # Reopen the actual distribution archive before recording its digest.
        extracted = Path(tmp) / "unpacked"
        run("ditto", "-x", "-k", package, extracted)
        restored = extracted / APP
        checked, nested = inspect_bundle(restored, build, root)
        if checked != product:
            raise ValueError("Check the architecture of the extracted Mac release.")
        verify(nested, team)
        run("xcrun", "stapler", "validate", restored)
        run("syspolicy_check", "distribution", restored)
        with package.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        os.link(package, output)
    return output, digest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("step", choices=("prepare", "finish"))
    parser.add_argument(
        "--stage", required=True, type=Path, help="Private staging directory"
    )
    parser.add_argument("--team", required=True, help="Developer ID team identifier")
    parser.add_argument(
        "--root", required=True, type=Path, help="Signed public TUF root metadata"
    )
    parser.add_argument("--build", required=True, type=int)
    parser.add_argument("--app", type=Path, help="Locally built two-engine Mac app")
    parser.add_argument(
        "--identity", help="Full Developer ID Application signing identity"
    )
    args = parser.parse_args()
    if sys.platform != "darwin":
        parser.error("Use a Mac with Xcode to sign a Mac release.")
    if args.build <= 0:
        parser.error("Choose a positive build number.")
    os.umask(0o077)
    stage = args.stage.resolve()
    try:
        root = args.root.read_bytes()
        if args.step == "prepare":
            if not args.app or not args.identity or stage.exists():
                parser.error("Supply --app, --identity and a new staging directory.")
            print(
                prepare(
                    args.app.absolute(),
                    stage,
                    args.team,
                    args.identity,
                    args.build,
                    root,
                )
            )
        else:
            if args.app or args.identity:
                parser.error(
                    "Use --app and --identity only when preparing the Mac release."
                )
            output, digest = finish(stage, args.team, args.build, root)
            print(f"{digest}  {output}")
    except (
        ValueError,
        OSError,
        subprocess.CalledProcessError,
        plistlib.InvalidFileException,
    ) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
