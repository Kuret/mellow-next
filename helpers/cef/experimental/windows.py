#!/usr/bin/env python3
"""Cross-build the Chromium + uBO runtime for Windows x64 on Linux."""

import argparse
import json
import os
import platform
import re
import subprocess
from pathlib import Path

import windows_toolchain as tools
from build import HERE, REPO, SETTINGS, digest, download, prepared_source, run, unpack, verify_windows

TARGETS = ("libcef", "cef_resources", "bootstrap")
CEF_SDK = {
    "url": "https://cef-builds.spotifycdn.com/cef_binary_158.0.7%2Bg8900448%2Bchromium-158.0.8127.108_windows64_minimal.tar.bz2",
    "sha256": "023833365c59078555fc083642083dfdd047213bc91f2fbf54074089bfc3e9af",
    "filename": "cef-windows64-minimal.tar.bz2",
}


def arguments(source, root):
    # CEF's own generator supplies this value for Windows builds.
    generator = (source / "cef/tools/gn_args.py").read_text()
    key = re.search(r"result\['alternate_cdm_storage_id_key'\] = '([a-f0-9]{32})'", generator)
    if not key:
        raise ValueError("Unexpected CEF version")
    if any(c in str(root) for c in '"$\n\r\\'):
        raise ValueError(f"Unsupported GN path {root}")
    linux = {
        "use_qt5", "use_qt6", "enable_linux_installer",
        "blink_heap_inside_shared_library", "enable_background_mode",
    }
    settings = [line for line in SETTINGS.read_text().splitlines() if line.split(" =")[0] not in linux]
    settings += [
        'target_os = "win"',
        # Skip Chromium's developer field trials. In particular, eagerly
        # resolving every USER32 import would require unused touch APIs.
        "disable_fieldtrial_testing_config = true",
        f'visual_studio_path = "{root}"',
        'visual_studio_version = "2026"',
        f'windows_sdk_path = "{root}/Windows Kits/10"',
        f'windows_sdk_version = "{tools.KIT}"',
        f'visual_studio_runtime_dirs = "{root}/bin"',
        "enable_cdm_host_verification = true",
        "enable_cdm_storage_id = true",
        f'alternate_cdm_storage_id_key = "{key[1]}"',
        "enable_rlz = true",
    ]
    return ("\n".join(settings) + "\n").encode()


def setup(source, folder, sdk, accept):
    stamp = folder / "prepared-windows.json"
    provenance = {
        "source": str(source),
        "tools": str(folder),
        "inputs": {
            path.name: digest(path)
            for path in (HERE / "windows-sources.json", HERE / "windows_toolchain.py",
                         source.parent / "prepared.json")
        },
    }
    if stamp.exists() and json.loads(stamp.read_bytes()) == provenance:
        return
    tools.inputs(folder)
    tools.microsoft(folder, accept)
    if sdk is None:
        sdk = folder / "cef"
        unpack(download(folder, CEF_SDK), sdk, "--strip-components=1")
    tools.chromium(source, folder)
    tools.sysroot(source, folder, sdk)
    tools.headers(source, folder)
    stamp.write_text(json.dumps(provenance, sort_keys=True))


def build(work, folder, sdk, accept, jobs, prepare_only):
    source = prepared_source(work)
    setup(source, folder, sdk, accept)
    runtime = source / "out/Windows"
    tools.write_if_changed(runtime / "args.gn", arguments(source, folder / "sysroot"))
    run(source, "buildtools/linux64/gn", "gen", "out/Windows", f"--threads={jobs}")
    tools.libraries(source, folder)
    command = ["ninja", "-C", "out/Windows", "-j", str(jobs)]
    if prepare_only:
        subprocess.run([*command, "-n", *TARGETS], cwd=source, check=True, stdout=subprocess.DEVNULL)
        return
    run(source, *command, *TARGETS)
    verify_windows(runtime)
    print(runtime)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work", type=Path, default=REPO / "target/cef-ubo")
    parser.add_argument("--tools", type=Path)
    parser.add_argument("--cef-sdk", type=Path)
    parser.add_argument("--accept-license", action="store_true", help="accept the Microsoft license required by xwin")
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--prepare-only", action="store_true")
    args = parser.parse_args()
    if platform.system() != "Linux" or platform.machine() != "x86_64":
        parser.error("Use an x86_64 Linux host.")
    if os.getuid() == 0:
        parser.error("Build CEF as an unprivileged user.")
    if args.jobs < 1:
        parser.error("Use a positive number of jobs.")
    os.umask(0o077)
    work = args.work.resolve()
    folder = (args.tools or work / "windows-tools").resolve()
    if folder.is_relative_to(work / "src"):
        parser.error("Keep the Windows toolchain outside the Chromium source tree.")
    work.mkdir(parents=True, exist_ok=True)
    build(work, folder, args.cef_sdk, args.accept_license, args.jobs, args.prepare_only)


if __name__ == "__main__":
    main()
