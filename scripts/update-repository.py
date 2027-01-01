#!/usr/bin/env python3
"""Build a signed TUF repository in a new directory. Never upload it."""

import argparse
import hashlib
import io
import json
import os
import shutil
import subprocess
import tarfile
import tempfile
import zipfile
from pathlib import Path

import release_desktop
import release_gecko
import release_ladybird
import release_linux
import release_macos
import release_windows
from release_android import check_stable, version_code

ROOT = Path(__file__).resolve().parent.parent
NAMES = json.loads((ROOT / "crates/update/products.json").read_text())
PRODUCTS = {name: key for key, name in NAMES.items()}
LIMIT = 2 * 1024**3
CHROMIUM = "Mellow-Next/cef-ubo/"
BLOCKER = CHROMIUM + "mellow-ublock/"
# Independent of the renderer. Match the relative path and byte digest of
# every file in the pinned 1.78.2 Chromium extension before signing.
BLOCKER_TREE = "625de6ccf84bbc8b6755afe08cdcc4a4000aa82ea427703d5dcc29eb8805c29b"


def digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def validate_file(path):
    if path.is_symlink() or not path.is_file() or not 0 < path.stat().st_size <= LIMIT:
        raise ValueError(f"Expected a regular release file at {path}.")


def check_chromium(files, contents):
    if any(path.startswith("Mellow-Next/cef/") for path in files):
        raise ValueError("The Linux package contains two Chromium runtimes.")
    required = {
        CHROMIUM + name
        for name in (
            "mellowcef",
            "libcef.so",
            "resources.pak",
            "locales/en-US.pak",
            "NOTICE.txt",
            "LICENSE.txt",
            "Chromium-LICENSE.txt",
            "CREDITS.html",
            "mellow-ublock/LICENSE.txt",
            "mellow-ublock/manifest.json",
        )
    }
    tree = hashlib.sha256()
    for name in sorted(contents):
        tree.update(name.encode())
        tree.update(b"\0")
        tree.update(contents[name])
    if not required <= files or tree.hexdigest() != BLOCKER_TREE:
        raise ValueError("Check the Chromium runtime and uBlock Origin files before signing.")


def check_relay_archive(path):
    # The Linux updater activates only a complete release. Reject extra
    # profiles, scripts, links, duplicate members and unusable file modes.
    base = "Mellow-Next-Relay"
    files = {
        f"{base}/{name}": 0o700
        for name in ("mellow-sync", "mellow-rescue", "mellow-relay", "mellow-relay-update")
    }
    files[f"{base}/PERSONAL-SYNC.md"] = 0o600
    directory = False
    with tarfile.open(path, "r|gz") as archive:
        for item in archive:
            if (
                item.name == base and item.isdir() and item.mode == 0o700
                and not directory and item.size == 0
            ):
                directory = True
                continue
            if (
                item.type not in (tarfile.REGTYPE, tarfile.AREGTYPE)
                or item.mode != files.pop(item.name, None)
                or not 0 < item.size <= 128 * 1024 * 1024
                or item.sparse is not None
            ):
                raise ValueError(f"Unexpected relay archive entry in {path.name}.")
    if files:
        raise ValueError(f"Incomplete Linux relay package in {path.name}.")


def check_contents(path, product, build, *, stable_root=None):
    # This is an extra check against accidentally including a paired test
    # package or a local profile. Build and verify the archive first.
    if product == release_ladybird.PRODUCT:
        release_ladybird.check_lab(path)
        return
    if product.startswith("relay-linux-"):
        check_relay_archive(path)
        return
    if product.startswith(("linux-", "relay-")):
        with tarfile.open(path, "r|gz") as archive:
            files = set()
            contents = {}
            gecko = {}
            chromium = release_linux.Chromium()
            for item in archive:
                if item.isdir():
                    continue
                if not item.isfile() or item.name in files:
                    raise ValueError(f"Unsupported archive entry in {path.name}.")
                if product == "linux-x64" and stable_root is not None:
                    if not item.name.startswith("Mellow-Next/") or Path(item.name).as_posix() != item.name:
                        raise ValueError(f"Unexpected Linux package entry {item.name!r}.")
                if product == "linux-x64" and item.name == release_linux.DESKTOP:
                    desktop = io.BytesIO(archive.extractfile(item).read())
                    chromium.read(item.name, desktop)
                    if stable_root is not None:
                        desktop.seek(0)
                        release_desktop.check_stream(
                            desktop, "mellow-desktop", "stable", build, stable_root
                        )
                elif product == "linux-x64" and item.name in release_linux.PARTS:
                    chromium.read(item.name, archive.extractfile(item))
                name = item.name.removeprefix("Mellow-Next/")
                if product == "linux-x64" and item.name != name and name in release_gecko.INPUTS:
                    gecko[name] = hashlib.file_digest(
                        archive.extractfile(item), "sha256"
                    ).hexdigest()
                if item.name.startswith(BLOCKER):
                    if item.mode & 0o022 or item.size > 2_500_000 or len(contents) >= 669:
                        raise ValueError("Unexpected uBlock Origin file.")
                    contents[item.name.removeprefix(BLOCKER)] = hashlib.file_digest(
                        archive.extractfile(item), "sha256"
                    ).digest()
                files.add(item.name)
        if product == "linux-x64":
            release_gecko.check_blocker(gecko.get(release_gecko.BLOCKER))
            release_gecko.check_audio(gecko)
            check_chromium(files, contents)
            chromium.check()
        if product.startswith("relay-docker-"):
            required = {"oci-layout", "index.json", "manifest.json"}
        else:
            required = {
                f"Mellow-Next/{tool}"
                for tool in (
                    "Mellow-Next",
                    "mellow-desktop",
                    "cef-ubo/mellowcef",
                    "gecko/firefox",
                )
            }
    else:
        with zipfile.ZipFile(path) as archive:
            files = set(archive.namelist())
            if len(files) != len(archive.infolist()) or archive.testzip():
                raise ValueError(f"Damaged ZIP or duplicate names at {path}.")
            if product.startswith(("macos-", "windows-")):
                release_gecko.check_zip(archive, product)
            if product.startswith("windows-"):
                release_windows.check_chromium(archive)
            nested = f"{release_macos.APP}/Contents/{release_macos.CHROMIUM}/Contents/MacOS/mellowcef"
            if product.startswith("macos-") and nested in files:
                release_macos.check_chromium(archive)
        if product == "android":
            subprocess.run(["apksigner", "verify", path], check=True)
            if version_code(path) != build:
                raise ValueError(
                    "The Android version code must match the release build number."
                )
            required = {"AndroidManifest.xml", "lib/arm64-v8a/libmellow_session.so"}
        elif product.startswith("macos-"):
            required = {"Mellow Next.app/Contents/MacOS/mellow-desktop"}
        else:
            required = {"mellow-desktop.exe", "cef-ubo/mellowcef.dll", "gecko/firefox.exe"}

    if not required <= files or any(
        name.startswith("/")
        or "\\" in name
        or ".." in name.split("/")
        or name.endswith(
            (
                ".sqlite",
                ".mellow.json",
                "setup-code.txt",
                "recovery-code.txt",
                "Mellow-Next.exe",
            )
        )
        for name in files
    ):
        raise ValueError(f"Check the contents of {path.name} before signing.")


def checked_inputs(paths, channel):
    seen = set()
    for path in paths:
        product = PRODUCTS.get(path.name)
        if product is None or product in seen:
            raise ValueError(f"Unknown or duplicate release package at {path}.")
        if product == release_ladybird.PRODUCT and (len(paths) != 1 or channel != "preview"):
            raise ValueError("Use a separate preview repository for the offline Ladybird lab.")
        validate_file(path)
        seen.add(product)
        yield product, path


def create(args, work):
    # Only the listed regular files enter the repository. No folder walks
    # through a build or key directory, and no references to mutable files.
    if args.android_cert_sha256 is not None and (
        args.channel != "stable" or not any(PRODUCTS.get(p.name) == "android" for p in args.package)
    ):
        raise ValueError("Use --android-cert-sha256 with a stable Android APK.")
    if (args.windows_cert_sha256 is not None or args.windows_ca is not None) and (
        args.channel != "stable" or not any(PRODUCTS.get(p.name) == "windows-x64" for p in args.package)
    ):
        raise ValueError("Use --windows-cert-sha256 and --windows-ca with a stable Windows ZIP.")
    mac_digests = {"macos-arm64": args.macos_arm64_sha256, "macos-x64": args.macos_x64_sha256}
    for mac, checksum in mac_digests.items():
        if checksum is not None and (
            args.channel != "stable" or not any(PRODUCTS.get(p.name) == mac for p in args.package)
        ):
            raise ValueError(f"Use --{mac}-sha256 with a stable {mac} ZIP.")
    packages = work / "packages"
    packages.mkdir()
    repo = work / "repository"
    expected = {}
    for product, path in checked_inputs(args.package, args.channel):
        name = f"{args.channel}-{args.build}-{path.name}"
        copy = packages / name
        shutil.copyfile(path, copy)
        if product in mac_digests and args.channel == "stable":
            release_macos.check_stable(
                copy, product, args.build, mac_digests[product], args.root.read_bytes()
            )
        if product == "windows-x64" and args.channel == "stable":
            release_windows.check_stable(
                copy, args.build, args.windows_cert_sha256, args.windows_ca, args.root.read_bytes()
            )
        check_contents(
            copy, product, args.build,
            stable_root=args.root.read_bytes() if args.channel == "stable" else None,
        )
        if product == "android" and args.channel == "stable":
            check_stable(copy, args.build, args.android_cert_sha256, args.root.read_bytes())
        expected[product] = (name, digest(copy))

    command = [
        "tuftool",
        "create",
        "--root",
        args.root.resolve(strict=True),
        "--outdir",
        repo,
        "--add-targets",
        packages,
        "--jobs",
        "4",
    ]
    for key in args.key:
        command.extend(["--key", key.resolve(strict=True)])
    for role, expiry in (
        ("timestamp", "in 48 hours"),
        ("snapshot", "in 7 days"),
        ("targets", "in 28 days"),
    ):
        command.extend(
            [f"--{role}-version", str(args.revision), f"--{role}-expires", expiry]
        )
    subprocess.run(command, check=True)

    # Root rotations must remain verifiable from older installations.
    current = json.loads(args.root.read_bytes())["signed"]["version"]
    if current > 1:
        if not args.previous_metadata:
            raise ValueError("Provide the earlier root metadata for this key rotation.")
        for n in range(1, current):
            root = args.previous_metadata / f"{n}.root.json"
            validate_file(root)
            if json.loads(root.read_bytes())["signed"]["version"] != n:
                raise ValueError(f"Incorrect root version in {root.name}.")
            shutil.copyfile(root, repo / "metadata" / root.name)

    # tuftool creates symlinks by default. Materialize the exact bytes
    # it signed before the source directory goes away.
    for product, (name, sha) in expected.items():
        dest = repo / "targets" / f"{sha}.{name}"
        if dest.is_symlink():
            dest.unlink()
            (packages / name).rename(dest)
        validate_file(dest)
        if digest(dest) != sha:
            raise ValueError(f"Package changed during signing at {name}.")
        cmd = [
            args.verifier,
            "--root",
            args.root,
            "--repository",
            repo,
            "--product",
            product,
            "--state",
            work / "check",
            "--channel",
            args.channel,
            "--installed",
            "0",
            "check",
        ]
        for anchor in ([repo / "metadata/1.root.json"] if current > 1 else []) + [
            args.root
        ]:
            cmd[2] = anchor
            verified = json.loads(subprocess.check_output(cmd))
            if verified["sha256"] != sha or verified["build"] != args.build:
                raise ValueError(f"Couldn’t verify the signed target for {product}.")
    if len(list((repo / "targets").iterdir())) != len(expected) or any(
        item.is_symlink() for item in repo.rglob("*")
    ):
        raise ValueError("The release contains unexpected files or links.")
    return repo


def number(text):
    value = int(text)
    if not 0 < value < 2**64 or str(value) != text:
        raise argparse.ArgumentTypeError(
            "Use a positive integer without leading zeros."
        )
    return value


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--root", required=True, type=Path, help="Signed public root metadata"
    )
    parser.add_argument(
        "--previous-metadata",
        type=Path,
        help="Previous metadata directory for root rotation",
    )
    parser.add_argument(
        "--key",
        required=True,
        type=Path,
        action="append",
        help="Local signing key for a release role. Repeat for each key.",
    )
    parser.add_argument("--channel", choices=("preview", "stable"), required=True)
    parser.add_argument(
        "--android-cert-sha256",
        help="SHA-256 fingerprint of the trusted app signing certificate for stable Android releases.",
    )
    for mac in release_macos.PRODUCTS.values():
        parser.add_argument(
            f"--{mac}-sha256",
            help=f"SHA-256 recorded on the Mac after verifying the notarized {mac} ZIP.",
        )
    parser.add_argument(
        "--windows-cert-sha256",
        help="SHA-256 fingerprint of the trusted signing certificate for stable Windows releases.",
    )
    parser.add_argument(
        "--windows-ca", type=Path,
        help="PEM file with trusted roots for Windows code signing and timestamps.",
    )
    parser.add_argument(
        "--build", required=True, type=number, help="Build number of these packages"
    )
    parser.add_argument(
        "--revision",
        required=True,
        type=number,
        help="New metadata version, including for renewals",
    )
    parser.add_argument(
        "--package",
        required=True,
        type=Path,
        action="append",
        help="Unpaired package. Repeat for each platform.",
    )
    parser.add_argument(
        "--out",
        required=True,
        type=Path,
        help="New directory for metadata and packages",
    )
    parser.add_argument(
        "--verifier", type=Path, default=ROOT / "target/release/mellow-update"
    )
    args = parser.parse_args()
    os.umask(0o077)
    output = args.out.absolute()
    if output.exists() or output.is_symlink():
        parser.error("Choose a new output directory.")
    output.parent.mkdir(parents=True, exist_ok=True)
    try:
        # Keep key paths, private build files and unverified staging data
        # outside any served directory.
        with tempfile.TemporaryDirectory(dir=output.parent) as temp:
            repo = create(args, Path(temp))
            if output.exists() or output.is_symlink():
                raise ValueError("The output directory is already in use.")
            repo.rename(output)
    except (
        ValueError,
        KeyError,
        OSError,
        tarfile.TarError,
        zipfile.BadZipFile,
        subprocess.CalledProcessError,
        subprocess.TimeoutExpired,
    ) as error:
        parser.error(str(error))
    print(output)


if __name__ == "__main__":
    main()
