#!/usr/bin/env python3
"""Sign a trusted personal Windows build with a certificate from the Personal store."""

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import tempfile
from pathlib import Path
from urllib.parse import urlsplit
from zipfile import ZIP_DEFLATED, BadZipFile, ZipFile

import release_windows

ROOT = Path(__file__).resolve().parents[1]
NAME = json.loads((ROOT / "crates/update/products.json").read_text())["windows-x64"]


def sign_tool(tool, certificate, timestamp):
    address = urlsplit(timestamp)
    if (
        address.scheme != "https"
        or not address.hostname
        or address.username is not None
        or address.password is not None
        or address.fragment
    ):
        raise ValueError(
            "Choose an HTTPS timestamp service without embedded credentials."
        )
    if (
        not tool.is_absolute()
        or tool.name.casefold() != "signtool.exe"
        or not tool.is_file()
    ):
        raise ValueError("Supply the full path to SignTool from the Windows SDK.")
    # /sha1 is a Windows certificate store selector. The file digest and
    # timestamp both use SHA-256. The release host checks a separate SHA-256 pin.
    selector = hashlib.sha1(certificate.read_bytes(), usedforsecurity=False).hexdigest()

    def sign(path):
        subprocess.run(
            [
                tool,
                "sign",
                "/sha1",
                selector,
                "/fd",
                "SHA256",
                "/tr",
                timestamp,
                "/td",
                "SHA256",
                path,
            ],
            check=True,
        )
        subprocess.run([tool, "verify", "/pa", "/all", "/tw", path], check=True)

    return sign


def package(source, expected, root, build, folder, sign):
    destination = folder / NAME
    if destination.exists() or destination.is_symlink():
        raise ValueError(
            "Choose a directory without an existing signed Windows package."
        )
    if not re.fullmatch(r"[a-fA-F0-9]{64}", expected):
        raise ValueError("Supply the SHA-256 digest of the trusted unsigned ZIP.")
    folder.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(dir=folder) as temp:
        work = Path(temp)
        copy = work / "original.zip"
        output = work / "signed.zip"
        shutil.copyfile(source, copy)
        with copy.open("rb") as stream:
            if hashlib.file_digest(stream, "sha256").hexdigest() != expected.lower():
                raise ValueError("The unsigned ZIP differs from the trusted build.")
        with ZipFile(copy) as archive:
            release_windows.stage(archive, work, build, root, unsigned=True)
            if archive.testzip():
                raise ValueError("The unsigned ZIP is damaged.")
            for name in sorted(release_windows.PUBLISHER):
                sign(work / name)
            with ZipFile(output, "x", ZIP_DEFLATED, compresslevel=4) as signed:
                for name in archive.namelist():
                    if name in release_windows.PUBLISHER:
                        signed.write(work / name, name)
                    else:
                        with (
                            archive.open(name) as original,
                            signed.open(name, "w") as target,
                        ):
                            shutil.copyfileobj(original, target, 1024 * 1024)
        with ZipFile(output) as signed:
            release_windows.check_entries(signed)
            if signed.testzip():
                raise ValueError("The signed ZIP is damaged.")
        # Publish on the same volume only if the destination is still free.
        os.link(output, destination)
    return destination


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--archive", required=True, type=Path, help="Unsigned personal ZIP"
    )
    parser.add_argument(
        "--sha256", required=True, help="SHA-256 recorded on the build host"
    )
    parser.add_argument(
        "--root", required=True, type=Path, help="Signed public TUF root metadata"
    )
    parser.add_argument("--build", required=True, type=int)
    parser.add_argument(
        "--signtool", required=True, type=Path, help="Full path to signtool.exe"
    )
    parser.add_argument(
        "--certificate",
        required=True,
        type=Path,
        help="Public signing certificate in DER format",
    )
    parser.add_argument(
        "--timestamp", required=True, help="HTTPS URL of the RFC 3161 timestamp service"
    )
    parser.add_argument(
        "--out", required=True, type=Path, help="Private output directory"
    )
    args = parser.parse_args()
    if os.name != "nt":
        parser.error("Use a Windows signing host with the Windows SDK.")
    os.umask(0o077)
    try:
        sign = sign_tool(args.signtool, args.certificate, args.timestamp)
        print(
            package(
                args.archive,
                args.sha256,
                args.root.read_bytes(),
                args.build,
                args.out.absolute(),
                sign,
            )
        )
    except (ValueError, BadZipFile, OSError, subprocess.CalledProcessError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
