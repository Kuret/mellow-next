#!/usr/bin/env python3
"""Build the patched Chromium runtime with uBlock Origin support on a Mac.

Run this on macOS with Xcode. It uses the same Chromium and CEF sources and the
same ublock-origin.patch as the Linux and Windows builds. macos.patch holds the
changes that only an app bundle needs.
"""

import argparse
import json
import os
import platform
import plistlib
import re
import shutil
import subprocess as sp
import sys
from pathlib import Path

if sys.version_info < (3, 11):
    sys.exit("Use Python 3.11 or newer. macOS ships an older one. Try `brew install python`.")

from build import HERE, PATCH, REPO, SETTINGS, SOURCES, checkout, digest, run, verify

MAC_PATCH = HERE / "macos.patch"
MAC_SOURCES = HERE / "macos-sources.json"
PINS = json.loads(MAC_SOURCES.read_bytes())
FRAMEWORK = "Chromium Embedded Framework"
TARGET = "cef_framework"
ARCHES = {"arm64": "arm64", "x64": "x86_64"}
SYMBOLS = ("cef_mellow_blocker_status_v2", "cef_mellow_background_v1")
# Chromium 158 is tested with the macOS 26.5 SDK (Xcode 26.6) and the 27.0 SDK
# (Xcode 27). Its own build files refuse anything older than 15.
SDK_TESTED = (26, 5)
SDK_MINIMUM = (15, 0)
# The Linux build leaves 26 GB of sources, 7 GB of output and 5 GB of archives.
FRESH_GB = 60
RESUME_GB = 20


class Problem(Exception):
    """Something to fix on this Mac before the build can start."""


def output(*command):
    try:
        done = sp.run(command, capture_output=True, text=True, check=False)
    except FileNotFoundError:
        return None
    return done.stdout.strip() if done.returncode == 0 else None


def sdk():
    """Return the SDK version, or explain what to install."""
    selected = output("xcode-select", "--print-path")
    if not selected:
        raise Problem("Install Xcode from the App Store, open it once and try again.")
    if "CommandLineTools" in selected:
        raise Problem(
            "The command line tools alone can’t build Chromium. Install Xcode, then run "
            "`sudo xcode-select --switch /Applications/Xcode.app`."
        )
    if not output("xcodebuild", "-version"):
        raise Problem(
            "Xcode isn’t ready. Run `sudo xcodebuild -license accept` and "
            "`xcodebuild -runFirstLaunch`, then try again."
        )
    version = output("xcrun", "--sdk", "macosx", "--show-sdk-version") or ""
    number = tuple(int(part) for part in re.findall(r"\d+", version)[:2])
    if len(number) < 2:
        number = (*number, 0)[:2] if number else (0, 0)
    if number < SDK_MINIMUM:
        raise Problem(f"Chromium needs the macOS 15 SDK or newer. This Xcode has {version or 'none'}.")
    # Xcode ships this compiler as a separate download since version 26.
    if not output("xcrun", "--sdk", "macosx", "metal", "--version"):
        raise Problem(
            "The Metal compiler is missing. Run `xcodebuild -downloadComponent MetalToolchain`."
        )
    return number


def check_host(work, source):
    """Fail within seconds rather than hours into a build."""
    if any(c in str(work) for c in " \"'$\\\n"):
        raise Problem(
            f"Chromium can’t build in {work}. Choose a --work path without spaces or quotes."
        )
    for tool in ("git", "curl"):
        if not shutil.which(tool):
            raise Problem(f"Install {tool} and try again.")
    number = sdk()
    if number < SDK_TESTED:
        print(
            f"Chromium 158 isn’t tested with the macOS {number[0]}.{number[1]} SDK. "
            "If the compiler reports errors in Apple’s headers, update Xcode.",
            file=sys.stderr,
        )
    needed = RESUME_GB if source.exists() else FRESH_GB
    free = shutil.disk_usage(work).free / 1e9
    if free < needed:
        raise Problem(f"The build needs {needed} GB of free disk space. {work} has {free:.0f} GB.")


def arguments(arch, source):
    """Start from the Linux settings, as the Windows build does."""
    generator = (source / "cef/tools/gn_args.py").read_text()
    key = re.search(r"result\['alternate_cdm_storage_id_key'\] = '([a-f0-9]{32})'", generator)
    if not key:
        raise ValueError("Unexpected CEF version")
    linux = {
        "target_cpu", "use_qt5", "use_qt6", "use_sysroot", "enable_linux_installer",
        "blink_heap_inside_shared_library",
    }
    settings = [line for line in SETTINGS.read_text().splitlines() if line.split(" =")[0] not in linux]
    settings += [
        'target_os = "mac"',
        f'target_cpu = "{arch}"',
        # The Xcode that xcode-select names. Google’s own copy needs a login.
        "use_system_xcode = true",
        # Skip Chromium’s developer field trials, as on Windows.
        "disable_fieldtrial_testing_config = true",
        # cef/BUILD.gn requires these on a Mac.
        "enable_cdm_host_verification = true",
        "enable_cdm_storage_id = true",
        f'alternate_cdm_storage_id_key = "{key[1]}"',
        "enable_rlz = true",
    ]
    return "\n".join(settings) + "\n"


def apply(source, *patches):
    # Apple’s patch(1) and GNU patch disagree on details. CEF uses git here too.
    run(source, "git", "apply", "-p1", "--whitespace=nowarn", *patches)


def fingerprint(source, host):
    pinned = {
        path.name: digest(path)
        for path in (HERE / "sources.json", MAC_SOURCES, PATCH, MAC_PATCH, SETTINGS)
    }
    pinned["host"] = host
    pinned["prepared"] = {name: digest(source / name) for name in SOURCES["before_patch"]}
    return pinned


def prepared_source(work, host):
    source = work / "src"
    stamp = work / "prepared.json"
    os.environ.update(
        GIT_CEILING_DIRECTORIES=str(work),
        PATH=os.pathsep.join(
            [str(source / "buildtools/mac"), str(source / "third_party/ninja"), os.environ["PATH"]]
        ),
        PYTHONDONTWRITEBYTECODE="1",
    )
    if source.exists():
        if not stamp.is_file():
            raise Problem(
                f"An earlier run stopped while unpacking. Delete {source} and start again. "
                "The downloads are kept."
            )
        if json.loads(stamp.read_bytes()) != fingerprint(source, host):
            raise Problem("The Chromium inputs changed. Start with a new --work directory.")
        return source
    checkout(work, source, [*PINS["common"], *PINS[host]])
    apply(source, PATCH, MAC_PATCH)
    stamp.write_text(json.dumps(fingerprint(source, host), sort_keys=True))
    return source


def output_directory(work, arch):
    return work / "src" / f"out/Mac-{arch}"


def check_framework(framework, arch):
    """Accept only our build of this CEF version, for one architecture."""
    binary = framework / "Versions/A" / FRAMEWORK
    if not binary.is_file() or binary.is_symlink():
        raise ValueError(f"The patched Chromium framework is missing at {framework}.")
    archs = sp.check_output(["lipo", "-archs", binary], text=True).split()
    if archs != [ARCHES[arch]]:
        raise ValueError(f"Expected the {ARCHES[arch]} framework. This one has {' '.join(archs)}.")
    exports = sp.check_output(["nm", "-gU", binary], text=True).split()
    for symbol in SYMBOLS:
        if "_" + symbol not in exports:
            raise ValueError(f"Missing export {symbol}")
    info = plistlib.loads((framework / "Versions/A/Resources/Info.plist").read_bytes())
    if info.get("CFBundleExecutable") != FRAMEWORK:
        raise ValueError("Unexpected CEF framework executable.")


def check_output(runtime, arch):
    version = f'#define CEF_VERSION "{SOURCES["cef"]["version"]}"'
    if version not in (runtime / "gen/cef/include/cef_version.h").read_text().splitlines():
        raise ValueError("Unexpected CEF version")
    flags = (runtime / "gen/components/variations/service/buildflags.h").read_text()
    if "#define BUILDFLAG_INTERNAL_FIELDTRIAL_TESTING_ENABLED() (0)" not in flags.splitlines():
        raise ValueError("Rebuild CEF without Chromium’s field trial testing config.")
    check_framework(runtime / (FRAMEWORK + ".framework"), arch)


def verified_runtime(work, arch):
    """For the packager. Return the finished build after checking its inputs."""
    source = work / "src"
    stamp = work / "prepared.json"
    if not stamp.is_file():
        raise ValueError(f"No finished Chromium build found in {work}.")
    recorded = json.loads(stamp.read_bytes())
    if recorded != fingerprint(source, recorded.get("host")):
        raise ValueError("The Chromium inputs changed. Build them again in a new --work directory.")
    runtime = output_directory(work, arch)
    if (runtime / "args.gn").read_text() != arguments(arch, source):
        raise ValueError("The Chromium build settings changed. Build it again.")
    check_output(runtime, arch)
    return runtime


def build(work, arch, jobs, prepare_only):
    host = platform.machine()
    source = prepared_source(work, host)
    runtime = output_directory(work, arch)
    runtime.mkdir(parents=True, exist_ok=True)
    settings = runtime / "args.gn"
    wanted = arguments(arch, source)
    if not settings.is_file() or settings.read_text() != wanted:
        settings.write_text(wanted)
    folder = runtime.relative_to(source)
    run(source, "gn", "gen", folder)
    ninja = ["ninja", "-C", str(folder), "-j", str(jobs)]
    if prepare_only:
        sp.run([*ninja, "-n", TARGET], cwd=source, check=True, stdout=sp.DEVNULL)
        print(f"The sources and the build graph are ready in {runtime}")
        return
    # Keep an idle laptop awake. Closing the lid still puts it to sleep.
    run(source, "caffeinate", "-ims", *ninja, TARGET)
    check_output(runtime, arch)
    print(runtime)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work", type=Path, default=REPO / "target/cef-ubo")
    parser.add_argument(
        "--arch", choices=sorted(ARCHES), default="arm64", help="processor of the finished app"
    )
    parser.add_argument("--jobs", type=int, default=os.cpu_count() or 4)
    parser.add_argument("--prepare-only", action="store_true")
    args = parser.parse_args()
    if platform.system() != "Darwin" or platform.machine() not in PINS:
        parser.error("Use a Mac. Linux and Windows builds have their own scripts.")
    if os.getuid() == 0:
        parser.error("Build CEF under an unprivileged user account.")
    if args.jobs < 1:
        parser.error("Use a positive number of jobs.")
    os.umask(0o077)
    work = args.work.resolve()
    work.mkdir(parents=True, exist_ok=True)
    try:
        check_host(work, work / "src")
        build(work, args.arch, args.jobs, args.prepare_only)
    except (Problem, ValueError) as error:
        parser.error(str(error))
    except sp.CalledProcessError as error:
        parser.error(f"{Path(str(error.cmd[0])).name} stopped with status {error.returncode}. Run the same command to resume.")


if __name__ == "__main__":
    main()
