#!/usr/bin/env python3
"""Build Gecko with generic Linux audio stream names or headless WebRender output."""

import argparse
import mmap
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from zipfile import ZipFile

if __package__:
    from . import build
else:
    import build

HERE = build.HERE / "compositor"
OUT = build.REPO / "target/gecko-compositor"
PATCH = HERE / "webrender.patch"
AUDIO_OUT = build.REPO / "target/gecko-audio"
AUDIO_PATCH = HERE / "audio.patch"
COMPAT_OUT = build.REPO / "target/gecko-audio-compat"
# Mozilla's own amd64 sysroot from the Firefox release toolchain.
SYSROOT_TASK = "U73-EM1wRTObw63G24CSQA"
SYSROOT = f"sysroot-{SYSROOT_TASK}.tar.zst"
# These are build inputs, separate from the stock Firefox binary archives.
WASI = "wasi-sdk-34.0-x86_64-linux.tar.gz"
WINRT = "Microsoft.WindowsAppRuntime.Redist.2.5.zip"
INPUTS = {
    SYSROOT: (
        (
            "https://firefox-ci-tc.services.mozilla.com/api/queue/v1/task/"
            f"{SYSROOT_TASK}/artifacts/public/build/sysroot-x86_64-linux-gnu.tar.zst"
        ),
        "0bb2fe750c2b8af3f3fa17c2518561317388c3140ac02e85f3bde3a7d949e8d4",
    ),
    WASI: (
        "https://github.com/WebAssembly/wasi-sdk/releases/download/wasi-sdk-34/" + WASI,
        "b761e3a0721dbae9c09a0059e5fdb2bf917d1b4a8a7b430fb3b5aafb0984b2c4",
    ),
    "fxc2.tar.gz": (
        "https://codeload.github.com/mozilla/fxc2/tar.gz/63ad74b7faa7033f2c1be9cc1cd0225241a1a9a5",
        "f60aa5f0c85a7b3d1cabfc3256a2197179a0ac9fb1256b5c565941d962d9a90a",
    ),
    "windows-0.62.2.crate": (
        "https://static.crates.io/crates/windows/windows-0.62.2.crate",
        "527fadee13e0c05939a6a05d5bd6eec6cd2e3dbd648b9f8e447c6518133d8580",
    ),
    WINRT: (
        "https://aka.ms/windowsappsdk/2.5/2.5.1/" + WINRT,
        "3c6d3b4d80a194bb4f9a9a91e00f074b7d539929ab53fb7dde3ef9d8a21ddbb4",
    ),
}
SANDBOXES = (
    "MOZ_SANDBOX",
    "MOZ_REQUIRE_SIGNING",
    "MOZ_USING_WASM_SANDBOXING",
    *(
        f"MOZ_WASM_SANDBOXING_{name}"
        for name in ("EXPAT", "GRAPHITE", "HUNSPELL", "OGG", "SOUNDTOUCH", "WOFF2")
    ),
)


def unpack(name, folder):
    pin = INPUTS[name][1]
    if folder.exists():
        build.verify(build.CACHE / name, pin)
        if (folder / ".mellow-source").read_text().strip() != pin:
            raise ValueError(f"Unexpected tool directory {folder}")
        return
    archive = build.fetch(name)
    with tempfile.TemporaryDirectory(dir=folder.parent) as temp:
        dest = Path(temp) / "tool"
        dest.mkdir()
        build.run(
            "tar", "-xf", archive, "--no-same-owner", "--strip-components=1", "-C", dest
        )
        (dest / ".mellow-source").write_text(pin + "\n")
        dest.rename(folder)


def patched_headers(inc, out):
    # Mirror Mozilla's mingw-dwrite_3 and mingw-enum fixes in a private
    # include directory. Only C++ needs overloaded COM methods.
    out.mkdir(exist_ok=True)
    for name, old, new in [
        (
            "dwrite_3.h",
            "virtual HRESULT STDMETHODCALLTYPE GetGlyphImageFormats_(",
            "virtual HRESULT STDMETHODCALLTYPE GetGlyphImageFormats(",
        ),
        ("windows.foundation.h", "enum PropertyType {", "enum PropertyType : int {"),
    ]:
        text = (inc / name).read_text()
        if text.count(old) == 1:
            text = text.replace(old, new)
        if text.count(new) != 1 or old in text:
            raise ValueError(f"Unexpected LLVM-MinGW definitions in {name}")
        path = out / name
        if not path.exists() or path.read_text() != text:
            path.write_text(text)


def windows_tools(env):
    # Keep the host compiler first on PATH. The mozconfig names the target
    # compiler explicitly, like Mozilla's build/mozconfig.mingwclang.
    driver = shutil.which("x86_64-w64-mingw32-clang", path=env["PATH"])
    if not driver:
        raise ValueError("Put LLVM-MinGW on PATH before building Gecko for Windows.")
    root = Path(driver).absolute().parent.parent
    env.update(LLVM_MINGW=str(root), WINEPREFIX=str(OUT / "winbuild"), WINEDEBUG="-all")
    tools = OUT / "tools"
    unpack("fxc2.tar.gz", tools / "fxc2")
    unpack("windows-0.62.2.crate", tools / "windows-0.62.2")
    fxc = tools / "fxc2"
    build.run(
        root / "bin/x86_64-w64-mingw32-clang++",
        "-static",
        "fxc2.cpp",
        "-o",
        tools / "bin/fxc2.exe",
        cwd=fxc,
        env=env,
    )
    shutil.copyfile(fxc / "dll/d3dcompiler_47.dll", tools / "bin/d3dcompiler_47.dll")

    # WIDL accepts the filename in the importlib declaration verbatim.
    inc = root / "generic-w64-mingw32/include"
    patched_headers(inc, tools / "mozwin")
    env["CPLUS_INCLUDE_PATH"] = str(tools / "mozwin")
    tlb = tools / "tlb"
    tlb.mkdir(exist_ok=True)
    shutil.copyfile(inc / "oleacc.dll.tlb", tlb / "oleacc.dll")
    shutil.copyfile(inc / "stdole2.tlb", tlb / "stdole2.tlb")
    recipe = build.SOURCE / "taskcluster/scripts/misc/build-WindowsAppSDK.sh"
    names = [
        line.split()[1]
        for line in recipe.read_text().splitlines()
        if line.startswith("cp ") and line.split()[1].endswith(".dll")
    ]
    if len(names) != 10 or any(Path(name).name != name for name in names):
        raise ValueError("Unexpected Windows App SDK package list.")
    sdk = OUT / "winappsdk"
    sdk.mkdir(exist_ok=True)
    with ZipFile(build.fetch(WINRT)) as redist, tempfile.TemporaryFile(dir=OUT) as buf:
        with redist.open("MSIX/win10-x64/Microsoft.WindowsAppRuntime.2.msix") as app:
            shutil.copyfileobj(app, buf)
        with ZipFile(buf) as runtime:
            for name in names:
                (sdk / name).write_bytes(runtime.read(name))


def version_file(source):
    # create_rc.py asks the local VCS for the version file's timestamp.
    # This Git index exists only in the unpacked source build directory.
    path = "config/milestone.txt"
    if not (source / ".git").is_dir():
        raise ValueError("The Gecko source build needs its own Git index.")
    if not subprocess.check_output(["git", "ls-files", "--", path], cwd=source):
        build.run("git", "add", "-f", "--", path, cwd=source)
        build.run(
            "git",
            "-c",
            "user.name=Mellow build",
            "-c",
            "user.email=build@localhost",
            "-c",
            "commit.gpgSign=false",
            "commit",
            "-q",
            "-m",
            "Track the version file for Windows resources",
            "--",
            path,
            cwd=source,
        )


def patch_source(source, patch=None):
    patch = patch or PATCH
    label = "WebRender patch" if patch == PATCH else "audio patch"
    command = ["git", "apply"]
    applied = subprocess.run(
        [*command, "--reverse", "--check", patch],
        cwd=source,
        stderr=subprocess.PIPE,
        check=False,
    )
    if applied.returncode:
        # git apply refuses a partial match. Never silently build stock Gecko.
        try:
            build.run(*command, "--check", patch, cwd=source, stderr=subprocess.PIPE)
        except subprocess.CalledProcessError as error:
            raise ValueError(
                f"This Gecko source tree does not match the {label}."
            ) from error
        build.run(*command, patch, cwd=source)
    build.run(*command, "--reverse", "--check", patch, cwd=source)


def verify_config(obj, *, compat=False):
    values = (obj / "config/autoconf.mk").read_text().splitlines()
    required = SANDBOXES
    if compat:
        required += ("MOZ_STDCXX_COMPAT",)
        sysroot = obj.parent / "sysroot"
        if (sysroot / ".mellow-source").read_text().strip() != INPUTS[SYSROOT][1]:
            raise ValueError("This Gecko build uses a different Linux sysroot.")
        for flag in (
            "CC_BASE_FLAGS",
            "CXX_BASE_FLAGS",
            "HOST_CC_BASE_FLAGS",
            "HOST_CXX_BASE_FLAGS",
        ):
            entries = [line for line in values if line.startswith(f"{flag} =")]
            if (
                len(entries) != 1
                or entries[0].count("--sysroot") != 1
                or f" --sysroot {sysroot} " not in entries[0] + " "
            ):
                raise ValueError(f"{flag} must use the pinned Linux sysroot.")
    for flag in required:
        if [entry for entry in values if entry.startswith(f"{flag} =")] != [
            f"{flag} = 1"
        ]:
            raise ValueError(f"Gecko configuration lacks {flag}.")


def copy_windows_for_test(destination):
    # Local Wine tests must not mix our build with the stock Gecko DLLs,
    # registry helpers, launcher or files signed for a different binary.
    obj = OUT / "windows"
    if (obj / "mellow-compositor.sha256").read_text().strip() != build.digest(PATCH):
        raise ValueError("Rebuild Gecko with the current WebRender patch.")
    verify_config(obj)
    stage = obj / "dist/firefox"
    names = (HERE / "windows.files").read_text().splitlines()
    files = build.runtime_files(stage, names, "gecko")
    build.verify_stage(stage)
    (destination / "gecko").mkdir(mode=0o700)
    for name, path in files.items():
        target = destination / name
        target.parent.mkdir(exist_ok=True, parents=True)
        shutil.copyfile(path, target)


def audio_digest(library):
    with (
        library.open("rb") as stream,
        mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as image,
    ):
        if image.find(b"Mellow Next audio\0") < 0:
            raise ValueError("Rebuild Gecko with the audio patch.")
    return build.digest(library) + "\n"


def copy_linux_audio(destination, *, compat=False):
    root = COMPAT_OUT if compat else AUDIO_OUT
    obj = root / "linux"
    if (obj / "mellow-audio.sha256").read_text().strip() != build.digest(AUDIO_PATCH):
        raise ValueError("Rebuild Gecko with the current audio patch.")
    verify_config(obj, compat=compat)
    stage = obj / "dist/firefox"
    build.verify_stage(stage)
    names = (HERE / "linux.files").read_text().splitlines()
    files = build.runtime_files(stage, names, "gecko")
    marker = files["gecko/mellow-audio.sha256"]
    if marker.read_text() != audio_digest(files["gecko/libxul.so"]):
        raise ValueError("Gecko’s audio stamp belongs to a different build.")
    files.update(build.support_files("credits"))
    for name in [
        "compositor.py",
        "compositor/common.mozconfig",
        "compositor/linux.mozconfig",
        "compositor/audio.patch",
        "compositor/linux.files",
    ]:
        files[f"credits/gecko/{name}"] = build.HERE / name
    files["credits/gecko/cubeb-license.txt"] = root / "src/media/libcubeb/LICENSE"
    build.copy_files(files, destination)


def environment(platform, root=None, *, compat=False):
    root = root or OUT
    config = root / f"{platform}.mozconfig"
    text = (HERE / "common.mozconfig").read_text() + (
        HERE / f"{platform}.mozconfig"
    ).read_text()
    if compat:
        unpack(SYSROOT, root / "sysroot")
        # Host utilities also build Mozilla’s libstdc++ compatibility code.
        text += (
            '\nac_add_options --with-sysroot="$MOZ_GECKO_OUT/sysroot"\n'
            'ac_add_options --with-host-sysroot="$MOZ_GECKO_OUT/sysroot"\n'
            "ac_add_options --enable-stdcxx-compat\n"
        )
    if not config.exists() or config.read_text() != text:
        config.write_text(text)
    state = root / "build-state"
    state.mkdir(exist_ok=True)
    (state / "machrc").write_text("[mach_telemetry]\nis_employee = false\n")
    return dict(
        os.environ,
        MOZ_GECKO_OUT=str(root),
        MOZBUILD_STATE_PATH=str(state),
        MOZCONFIG=str(config),
        MOZ_BUILD_DATE=build.BUILD_ID,
        MACH_NO_INTERACTIVE="1",
        DISABLE_TELEMETRY="1",
        MOZ_NOSPAM="1",
        MOZ_CRASHREPORTER_DISABLE="1",
        MOZBUILD_TELEMETRY="0",
        PYTHONDONTWRITEBYTECODE="1",
    )


def build_source(platform, jobs, refresh, *, audio=False, compat=False):
    if compat and not audio:
        raise ValueError("Use the compatibility sysroot only with the Linux audio build.")
    if audio and platform != "linux":
        raise ValueError("The audio build requires Linux.")
    root = COMPAT_OUT if compat else AUDIO_OUT if audio else OUT
    patch = AUDIO_PATCH if audio else PATCH
    build.OUT = root
    build.SOURCE = root / "src"
    build.FILES.update(INPUTS)
    build.CACHE.mkdir(parents=True, exist_ok=True)
    (root / "tools/bin").mkdir(parents=True, exist_ok=True)
    obj = root / platform
    stamp = obj / ("mellow-audio.sha256" if audio else "mellow-compositor.sha256")
    build.prepare_source()
    version_file(build.SOURCE)
    patch_source(build.SOURCE, patch)
    build.install_modules()
    env = environment(platform, root, compat=compat)
    unpack(WASI, root / "wasi")
    if platform == "windows":
        windows_tools(env)
    pin = build.digest(patch)
    if refresh:
        if not stamp.exists() or stamp.read_text().strip() != pin:
            raise ValueError(f"Build {patch.name} before refreshing the modules.")
        verify_config(obj, compat=compat)
    else:
        stamp.unlink(missing_ok=True)
        build.run("./mach", "--no-interactive", "configure", cwd=build.SOURCE, env=env)
        verify_config(obj, compat=compat)
        build.run(
            "./mach",
            "--no-interactive",
            "build",
            "-j",
            str(jobs),
            cwd=build.SOURCE,
            env=env,
        )
        verify_config(obj, compat=compat)
        stamp.write_text(pin + "\n")
    build.run(
        shutil.which("gmake") or "make",
        "-C",
        obj / "browser/installer",
        "-s",
        "stage-package",
        cwd=build.SOURCE,
        env=env,
    )
    stage = obj / "dist/firefox"
    # These are our builds. Never transplant signatures from the artifact build.
    build.stage_runtime(stage, obj, build.fetch("ublock.xpi"))
    if audio:
        (stage / "mellow-audio.sha256").write_text(audio_digest(stage / "libxul.so"))


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("platform", choices=("linux", "windows"))
    cli.add_argument("-j", "--jobs", type=int, default=10)
    cli.add_argument(
        "--refresh", action="store_true", help="rebuild after JavaScript-only changes"
    )
    cli.add_argument(
        "--audio", action="store_true", help="use generic Linux audio stream names"
    )
    cli.add_argument(
        "--linux-compat",
        action="store_true",
        help="build the audio helper with Mozilla’s pinned Linux sysroot",
    )
    cli.add_argument(
        "--copy-linux", type=Path, help="copy the verified Linux audio build"
    )
    args = cli.parse_args()
    if sys.platform != "linux" or os.uname().machine != "x86_64" or args.jobs < 1:
        cli.error("Use an x86-64 Linux host with at least one build job.")
    os.umask(0o077)
    if args.linux_compat and (not args.audio or args.platform != "linux"):
        cli.error("Use --linux-compat with linux --audio.")
    if args.copy_linux:
        if not args.audio or args.platform != "linux" or args.refresh:
            cli.error("Use --copy-linux with linux --audio.")
        copy_linux_audio(args.copy_linux, compat=args.linux_compat)
    else:
        build_source(
            args.platform,
            args.jobs,
            args.refresh,
            audio=args.audio,
            compat=args.linux_compat,
        )
