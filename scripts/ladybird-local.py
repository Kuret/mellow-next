#!/usr/bin/env python3
"""Build a native Ladybird check that accepts no URLs or user profiles."""

import argparse
import hashlib
import json
import os
import platform
import shutil
import subprocess as sp
import sys
import tarfile
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
HELPER = REPO / "helpers" / "ladybird"
TARGET = "mellow-ladybird-check"
GUIDE = "mellow-ladybird-guide"
TIMES = {
    "paint_ms",
    "click_ms",
    "key_ms",
    "scale_up_ms",
    "dense_click_ms",
    "scale_down_ms",
    "wheel_ms",
}


def lock(handle):
    if os.name == "nt":
        import msvcrt

        msvcrt.locking(handle.fileno(), msvcrt.LK_NBLCK, 1)
    else:
        import fcntl

        fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)


def prepare(root, pin):
    revision = pin["revision"]
    archive = root / "ladybird.tar.gz"
    source = root / "src"
    with tempfile.TemporaryDirectory(prefix="s", dir=root) as work:
        stage = Path(work)
        package = archive if archive.exists() else stage / archive.name
        if not package.exists():
            sp.run(
                [
                    "curl.exe" if os.name == "nt" else "curl",
                    "--fail",
                    "--show-error",
                    "--location",
                    "--retry",
                    "3",
                    "--proto",
                    "=https",
                    "--proto-redir",
                    "=https",
                    "--output",
                    package,
                    f"https://codeload.github.com/LadybirdBrowser/ladybird/tar.gz/{revision}",
                ],
                check=True,
            )
        with package.open("rb") as stream:
            if hashlib.file_digest(stream, "sha256").hexdigest() != pin["sha256"]:
                raise ValueError(f"Ladybird source checksum mismatch in {package}")
        if package != archive:
            package.replace(archive)
        if not source.exists():
            # Avoid a second 40-character revision in Windows paths.
            def strip_prefix(member, folder):
                top, _, name = member.name.partition("/")
                if top != f"ladybird-{revision}" or not (
                    member.isdir() or member.isfile()
                ):
                    raise ValueError(f"Unexpected Ladybird source entry {member.name}")
                if not name and member.isdir():
                    return None
                return tarfile.data_filter(member.replace(name=name), folder)

            with tarfile.open(archive, "r:gz") as tree:
                tree.extractall(stage, filter=strip_prefix)
            if not (stage / "Meta" / "ladybird.py").is_file():
                raise ValueError("Missing Ladybird build script.")
            stage.rename(source)
    return source


def toolchain(system, machine):
    arch = machine.lower()
    if system == "Darwin" and arch in ("arm64", "x86_64"):
        return (
            "clang",
            "clang++",
            ("arm64" if arch == "arm64" else "x64") + "-osx-dynamic",
        )
    if system == "Windows" and arch in ("x86_64", "amd64"):
        return "clang-cl", "clang-cl", None
    if system == "Linux" and arch == "x86_64":
        return "clang", "clang++", "x64-linux-dynamic"
    raise ValueError(f"No Ladybird test build for {system} {machine}.")


def build(source, tools, jobs, *, guide=False):
    cc, cxx, triplet = tools
    directory = source / "Build" / "release"
    vcpkg = directory.with_name("vcpkg-release")
    env = dict(
        os.environ,
        CC=cc,
        CXX=cxx,
        GIT_CEILING_DIRECTORIES=str(source.parent),
        GIT_TERMINAL_PROMPT="0",
        LADYBIRD_SOURCE_DIR=str(source),
        LADYBIRD_MAIN_SOURCE_DIR=str(source),
        VCPKG_ROOT=str(vcpkg),
        VCPKG_DISABLE_METRICS="1",
        VCPKG_MAX_CONCURRENCY=jobs,
        CARGO_BUILD_JOBS=jobs,
        PATH=os.environ["PATH"] + os.pathsep + str(vcpkg),
    )

    def run(*args):
        sp.run(args, cwd=source, env=env, check=True)

    # Reuse the Linux lab's generated build graph. Otherwise follow the
    # upstream Release preset with one extra CMake target. On Windows the
    # vcpkg toolchain installs its own dependencies at configure time.
    cache = directory / "CMakeCache.txt"
    include = (HELPER / "project.cmake").as_posix()
    if (
        not (directory / "build.ninja").exists()
        or not cache.exists()
        or not any(
            line.startswith("CMAKE_PROJECT_ladybird_INCLUDE:")
            and line.endswith("=" + include)
            for line in cache.read_text(encoding="utf-8").splitlines()
        )
    ):
        preset = ("--preset", "Release", "-j", jobs)
        run(sys.executable, "Meta/ladybird.py", "vcpkg", *preset)
        # Upstream checks the repository revision after an interrupted
        # bootstrap, even if vcpkg itself was never produced.
        if not (vcpkg / ("vcpkg" if triplet else "vcpkg.exe")).is_file():
            run(
                vcpkg / ("bootstrap-vcpkg.sh" if triplet else "bootstrap-vcpkg.bat"),
                "-disableMetrics",
            )
        options = []
        if triplet:
            run(
                sys.executable,
                "Meta/ladybird.py",
                "deps",
                *preset,
                "--cc",
                cc,
                "--cxx",
                cxx,
            )
            options += [
                "-DVCPKG_MANIFEST_INSTALL=OFF",
                f"-DVCPKG_TARGET_TRIPLET={triplet}",
                f"-DVCPKG_HOST_TRIPLET={triplet}",
            ]
        if triplet == "x64-linux-dynamic":
            options += [
                "-DCMAKE_CXX_FLAGS_RELEASE=-O2 -DNDEBUG",
                "-DCMAKE_C_FLAGS_RELEASE=-O2 -DNDEBUG",
            ]
        run(
            "cmake",
            "--preset",
            "Release",
            "-S",
            ".",
            "-B",
            directory,
            f"-DCMAKE_C_COMPILER={cc}",
            f"-DCMAKE_CXX_COMPILER={cxx}",
            "-DBUILD_TESTING=OFF",
            "-DLADYBIRD_ENABLE_UPDATE_CHECK=OFF",
            "-DLADYBIRD_ENABLE_SPARKLE=OFF",
            "-DLADYBIRD_ENABLE_CCACHE=OFF",
            f"-DCMAKE_PROJECT_ladybird_INCLUDE={include}",
            *options,
        )
    targets = [TARGET, GUIDE] if guide else [TARGET]
    run("cmake", "--build", directory, "--target", *targets, "-j", jobs)
    return directory


def linux_command(directory, binary):
    # Match the loopback tests. No host files from the developer's home.
    args = [
        "bwrap",
        "--die-with-parent",
        "--new-session",
        "--unshare-all",
        "--setenv",
        "HOME",
        "/tmp",
        "--setenv",
        "TMPDIR",
        "/tmp",
        "--setenv",
        "XDG_RUNTIME_DIR",
        "/tmp",
        "--setenv",
        "LANG",
        "C.UTF-8",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--tmpfs",
        "/tmp",
        "--tmpfs",
        "/dev/shm",
        "--ro-bind",
        HELPER / "fonts.conf",
        "/etc/fonts/fonts.conf",
    ]
    for path in (
        "/usr",
        "/bin",
        "/lib",
        "/lib64",
        "/etc/ld.so.cache",
        "/etc/hosts",
        "/etc/nsswitch.conf",
    ):
        if Path(path).exists():
            args += ["--ro-bind", path, path]
    for part in (
        "bin",
        "lib",
        "libexec",
        "share",
        "vcpkg_installed/x64-linux-dynamic/lib",
    ):
        path = directory / part
        args += ["--ro-bind", path, path]
    return [*args, "--chdir", "/tmp", "--", binary]


def parse_result(stdout):
    matches = [line[5:] for line in stdout.splitlines() if line.startswith(b"MLB1 ")]
    if len(matches) != 1:
        raise ValueError("Expected one result from the Ladybird check.")
    result = json.loads(matches[0])
    if (
        not isinstance(result, dict)
        or result.keys() != TIMES
        or any(type(value) is not int or value < 0 for value in result.values())
    ):
        raise ValueError("Incomplete Ladybird timing data.")
    return result


def check(directory, system):
    binary = directory / "bin" / (TARGET + (".exe" if system == "Windows" else ""))
    with tempfile.TemporaryDirectory(prefix="mlb-") as work:
        env = {
            "HOME": work,
            "TMPDIR": work,
            "TEMP": work,
            "TMP": work,
            "PATH": "/usr/bin:/bin",
        }
        command = [binary]
        if system == "Windows":
            windows = os.environ["SystemRoot"]
            env.update(
                SystemRoot=windows,
                WINDIR=windows,
                PATH=os.pathsep.join(
                    [str(binary.parent), str(Path(windows) / "System32"), windows]
                ),
                USERPROFILE=work,
                APPDATA=work,
                LOCALAPPDATA=work,
            )
        elif system == "Linux":
            command = linux_command(directory, binary)
        result = sp.run(
            command,
            cwd=work,
            env=env,
            stdin=sp.DEVNULL,
            stdout=sp.PIPE,
            check=True,
            timeout=60,
        )
        return parse_result(result.stdout)


def guide_options(parser, args, system):
    window = args.guide or args.verify_guide
    enabled = window or args.check_guide
    if not window and (args.engines or args.zoom is not None):
        parser.error("Use --guide or --verify-guide to choose engines or set the zoom.")
    if enabled and args.alpha:
        parser.error("The trail guide comparison needs the newer Ladybird snapshot.")
    if not window:
        return None
    names = args.engines or ["Ladybird", "Chromium"]
    if len(set(names)) != len(names) or len(names) < 2 or "Ladybird" not in names:
        parser.error(
            "Choose Ladybird and at least one other engine. List each engine once."
        )
    if system not in ("Linux", "Darwin") and "WebKit" in names:
        parser.error("The WebKit comparison requires Linux or macOS.")
    zoom = args.zoom if args.zoom is not None else 100
    if not 50 <= zoom <= 200:
        parser.error("Choose a zoom level from 50% to 200%.")
    return [",".join(names), str(zoom)]


def compare(directory, system, jobs, options, *, verify=False):
    binary = directory / "bin" / (GUIDE + (".exe" if system == "Windows" else ""))
    if not binary.is_file():
        raise FileNotFoundError(binary)
    env = dict(os.environ, MELLOW_LADYBIRD_GUIDE=str(binary))
    if verify:
        env["MELLOW_GUIDE_VERIFY"] = "1"
    else:
        env.pop("MELLOW_GUIDE_VERIFY", None)
    # Keep both the comparison app and its tests out of the packaging tree.
    flags = [
        "--release",
        "--locked",
        "--jobs",
        str(jobs),
        "--target-dir",
        REPO / "target" / "ladybird" / "desktop",
        "--features",
        "ladybird-guide",
    ]
    sp.run(
        [
            "cargo",
            "test",
            "-p",
            "mellow-host",
            *flags,
            "--test",
            "web",
            "--",
            "ladybird_guide::compiled_page_needs_no_origin",
            "--ignored",
            "--exact",
        ],
        cwd=REPO,
        env=env,
        check=True,
    )
    if options:
        sp.run(
            [
                "cargo",
                "run",
                "-p",
                "mellow-desktop",
                *flags,
                "--",
                "--compare-guide",
                *options,
            ],
            cwd=REPO,
            env=env,
            check=True,
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        "--check-guide",
        action="store_true",
        help="test the Ladybird guide helper without opening a window",
    )
    mode.add_argument(
        "--guide",
        action="store_true",
        help="compare the built-in trail guide in a temporary window",
    )
    mode.add_argument(
        "--verify-guide",
        action="store_true",
        help="check linked input with each engine in turn, then close the window",
    )
    parser.add_argument(
        "--engines",
        nargs="+",
        choices=["Ladybird", "Gecko", "Chromium", "WebKit"],
        help="choose the leading engine first",
    )
    parser.add_argument("--zoom", type=int, help="page zoom percentage for the guide")
    parser.add_argument("--root", type=Path, default=REPO / "target" / "ladybird")
    parser.add_argument(
        "--alpha", action="store_true", help="use the revision pinned by Elaris"
    )
    parser.add_argument("--jobs", "-j", type=int, default=8)
    parser.add_argument("--repeat", type=int, default=1)
    args = parser.parse_args()
    system, machine = platform.system(), platform.machine()
    tools = toolchain(system, machine)
    options = guide_options(parser, args, system)
    guide = options is not None or args.check_guide
    if system == "Windows" and not os.getenv("VCINSTALLDIR"):
        parser.error("Use a Visual Studio developer shell with Clang-CL.")
    if system == "Linux" and not shutil.which("bwrap"):
        parser.error("Install bubblewrap for the Linux check.")
    if min(args.repeat, args.jobs) < 1:
        parser.error("Choose at least one job and one run.")
    if sys.version_info < (3, 12):
        parser.error("Use Python 3.12 or later.")
    pins = json.loads((HELPER / "pins.json").read_text(encoding="utf-8"))
    pin = pins["alpha" if args.alpha else "snapshot"]
    root = args.root.resolve() / pin["revision"]
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    with (root / ".build.lock").open("a+b") as handle:
        lock(handle)
        directory = build(prepare(root, pin), tools, str(args.jobs), guide=guide)
        for _ in range(args.repeat):
            print(
                json.dumps(
                    {
                        "revision": pin["revision"],
                        "system": system,
                        "machine": machine,
                        **check(directory, system),
                    }
                ),
                flush=True,
            )
        if guide:
            compare(directory, system, args.jobs, options, verify=args.verify_guide)


if __name__ == "__main__":
    main()
