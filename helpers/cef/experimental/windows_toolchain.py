"""Pin the Windows-only Chromium inputs for the x64 Linux cross-build."""

import json
import os
import re
import shutil
import tarfile
import zipfile
from pathlib import Path

from build import HERE, REPO, digest, download, run, unpack, verify

PINS = json.loads((HERE / "windows-sources.json").read_bytes())
KIT = "10.0.28000.0"
MSVC = "14.52.37025"
ARCHES = (("x86_64", "x64"), ("x86", "x86"))
MINIMAL = {
    name: hash_value
    for hash_value, name in (
        line.split() for line in (REPO / "scripts/windows-cef.sha256").read_text().splitlines()
    )
}


def link(target, name):
    name.parent.mkdir(parents=True, exist_ok=True)
    relative = os.path.relpath(target, name.parent)
    if name.is_symlink():
        if os.readlink(name) == relative:
            return
        name.unlink()
    name.symlink_to(relative)


def write_if_changed(path, data):
    if not path.is_file() or path.read_bytes() != data:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)


def inputs(tools):
    tools.mkdir(parents=True, exist_ok=True)
    for name, info in PINS.items():
        if name != "vs_manifest":
            download(tools, dict(info, filename=name))


def microsoft(tools, accept):
    # The manifest is the selected item of VS 18's release channel. Pinning
    # the VS catalog also pins xwin's choices of SDK, CRT and ATL packages.
    channel = tools / "vschannel.json"
    write_if_changed(channel, json.dumps({"channelItems": [PINS["vs_manifest"]]}).encode())
    binary = tools / "xwin"
    with tarfile.open(tools / "xwin.tgz") as archive:
        exe = archive.extractfile("xwin-0.10.0-x86_64-unknown-linux-musl/xwin")
        write_if_changed(binary, exe.read())
    binary.chmod(0o700)
    cache = tools / ".xwin-v18"
    windows = tools / "windows18"
    run(
        tools, binary, "--cache-dir", cache, "--manifest", channel,
        *(["--accept-license"] if accept else []),
        "--timeout", "5m", "--http-retry", "4", "--include-atl",
        "--arch", "x86_64,x86", "splat", "--output", windows,
    )
    # lld-link treats missing PDBs for static CRT and ATL objects as fatal.
    # These are build inputs only. No library symbols go into the ZIP.
    for archive in (cache / "dl").glob("Microsoft.VC.*.vsix"):
        with zipfile.ZipFile(archive) as source:
            for path in source.namelist():
                if not path.startswith(f"Contents/VC/Tools/MSVC/{MSVC}/"):
                    continue
                for arch, cpu in ARCHES:
                    if re.search(rf"/lib/{cpu}/[^/]+\.pdb$", path):
                        write_if_changed(
                            windows / "crt/lib" / arch / Path(path).name, source.read(path)
                        )
    for name in ("libcmt.amd64.pdb", "atls.amd64.pdb"):
        if not (windows / "crt/lib/x86_64" / name).is_file():
            raise ValueError(f"Missing package file {name}")
    with zipfile.ZipFile(tools / "dia.vsix") as archive:
        for path in archive.namelist():
            suffix = path.removeprefix("Contents/DIA%20SDK/")
            if suffix.startswith(("include/", "lib/amd64/")) and not path.endswith("/"):
                write_if_changed(tools / "sysroot/DIA SDK" / suffix, archive.read(path))


def sysroot(source, tools, cef):
    """Provide GN's SetEnv layout without requiring an installed Visual Studio."""
    root = tools / "sysroot"
    sdk = root / "Windows Kits/10"
    vc = root / "VC/Tools/MSVC" / MSVC
    windows = tools / "windows18"
    clang = source / "third_party/llvm-build/Release+Asserts"
    link(windows / "crt/include", vc / "include")
    link(windows / "sdk/include", sdk / "Include" / KIT)
    link(sdk / "Include", sdk / "include")
    link(sdk / "Lib", sdk / "lib")
    link(sdk / "bin", sdk / "Bin")
    link(clang / "bin/clang-cl", root / "bin/cl.exe")
    link(clang / "bin/llvm-ar", clang / "bin/llvm-lib")

    def relative(*paths):
        return [list(p.relative_to(root).parts) for p in paths]

    for arch, cpu in ARCHES:
        link(windows / "crt/lib" / arch, vc / "lib" / cpu)
        for group in ("um", "ucrt"):
            link(windows / "sdk/lib" / group / arch, sdk / "Lib" / KIT / group / cpu)
        headers = ["ucrt", "shared", "um", "winrt", "cppwinrt"]
        env = {
            "VSINSTALLDIR": [["."]],
            "VCINSTALLDIR": [["VC"]],
            "VCToolsInstallDir": relative(vc),
            "WINDOWSSDKDIR": relative(sdk),
            "PATH": [["bin"]],
            "INCLUDE": relative(vc / "include", *(sdk / "Include" / KIT / h for h in headers)),
            "LIB": relative(vc / "lib" / cpu, *(sdk / "Lib" / KIT / d / cpu for d in ("um", "ucrt"))),
        }
        write_if_changed(sdk / f"bin/SetEnv.{cpu}.json", json.dumps({"env": env}).encode())

    # GN checks for the D3D redistributables in Microsoft's directory layout.
    # Only d3dcompiler_47.dll is packaged from here. Ninja builds dxcompiler.
    for name in ("d3dcompiler_47.dll", "dxcompiler.dll"):
        origin = cef / "Release" / name
        verify(origin, MINIMAL[name])
        write_if_changed(sdk / "Redist/D3D/x64" / name, origin.read_bytes())


def aliases(roots, names):
    # The SDK assumes a case-insensitive filesystem. Limit aliases to actual
    # spellings in the source tree and linker inputs.
    wanted = {}
    for name in names:
        wanted.setdefault(name.lower(), set()).add(name)
    for folder in roots:
        if not folder.is_dir():
            continue
        for path in folder.iterdir():
            if path.is_file() and not path.is_symlink():
                for spelling in wanted.get(path.name.lower(), ()):
                    destination = folder / spelling
                    if not destination.exists():
                        link(path, destination)


def spellings(source, *args):
    return set(run(
        source, "rg", "--no-filename", "--no-heading", "--no-line-number",
        "--only-matching", "--no-ignore", *args, capture=True,
    ).splitlines())


def headers(source, tools):
    windows = tools / "windows18"
    names = spellings(
        source, "-g", "*.{h,c,cc,hpp,cpp,inc,inl,idl,mm,rc}", "-g", "!out/**",
        "-g", "!**/testdata/**", "-g", "!**/web_tests/**", "-g", "!**/node_modules/**",
        "--replace", "$1", r'^\s*#\s*include\s*[<"]([a-zA-Z0-9._-]+)[>"]', ".", windows,
    )
    aliases([windows / "crt/include", *(windows / "sdk/include").iterdir()], names)


def libraries(source, tools):
    names = spellings(source, "-g", "*.ninja", r"\b[\w.-]+\.lib\b", "out/Windows")
    for group in ("crt/lib", "sdk/lib/ucrt", "sdk/lib/um"):
        aliases((tools / "windows18" / group).iterdir(), names)


def chromium(source, tools):
    third = source / "third_party"
    for package, target in (
        ("dx", "microsoft_dxheaders"),
        ("multimedia-redirection", "microsoft_multimedia_redirection"),
        ("webauthn", "microsoft_webauthn"),
    ):
        unpack(tools / f"{package}.tar.gz", third / target / "src", "--strip-components=1")
    for name in ("webview2", "wtl"):
        with zipfile.ZipFile(tools / f"{name}.zip") as archive:
            for member in archive.infolist():
                target = third / name / member.filename
                if not target.exists():
                    archive.extract(member, third / name)
    unpack(tools / "clang-win.tar.xz", third / "llvm-build/Release+Asserts")
    rc = source / "build/toolchain/win/rc/linux64/rc"
    shutil.copyfile(tools / "rc", rc)
    rc.chmod(0o700)

    # CEF requires the Windows CDM flags on the target. Leave the host tools
    # on their Linux defaults, as in a native Linux build.
    toolchain = source / "build/toolchain/linux/BUILD.gn"
    if digest(toolchain) == "663b6cb9f1e12073e4e9313047bb8945e10a502f9461c13274e4d7fb94fd5ddb":
        contents = toolchain.read_text()
        start = contents.index('clang_toolchain("clang_x64")')
        insert = contents.index("  toolchain_args = {\n", start) + len("  toolchain_args = {\n")
        toolchain.write_text(contents[:insert] + (
            '    if (target_os == "win") {\n'
            '      enable_cdm_host_verification = false\n'
            '      enable_cdm_storage_id = false\n'
            '    }\n'
        ) + contents[insert:])
    verify(toolchain, "bd98aa5846bc777951f7e7d10381ff75524a635c9d040bdec1cf435720b57c08")
