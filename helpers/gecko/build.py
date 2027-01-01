#!/usr/bin/env python3
"""Build a private Gecko test renderer from a pinned release using mach artifacts."""

import argparse
import functools
import hashlib
import json
import os
import plistlib
import runpy
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
OUT = REPO / "target/gecko-build"
CACHE = OUT / "archives"
SOURCE = OUT / "src"
BUILD_ID = "20261218144139"
VERSION = "162.0.2"
RELEASE = f"https://archive.mozilla.org/pub/firefox/releases/{VERSION}/"
FILES = {
    "source.tar.xz": (
        RELEASE + f"source/firefox-{VERSION}.source.tar.xz",
        "312432a0453baa759c94f2470a2b3010a87e3b6ade026dc24eb3488b0872c233308c12c9a65ea04776f89393531259e90de2fa153fdf8146a295a625db8e8bb7",
    ),
    "firefox.tar.xz": (
        RELEASE + f"linux-x86_64/en-US/firefox-{VERSION}.tar.xz",
        "838bb64bf6d99e525fcff914ee0cbfe3a27c2644299eb1af717a50a6653301abf3f92d65c7ec8ef74b9c54c32cb9d01bfdb7eac14c02bc56a6804c6ac79b39aa",
    ),
    "firefox.dmg": (
        RELEASE + f"mac/en-US/Firefox%20{VERSION}.dmg",
        "4ecd0c830233f86713f67e27876f912b77fff567a9f469872b91203ffef19d7d6f9cb9e6218a45c76bb3adc6434f35698e14b8b728f1084c4ae42e8e45a4293e",
    ),
    "setup-x64.exe": (
        RELEASE + f"win64/en-US/Firefox%20Setup%20{VERSION}.exe",
        "c6c45593d5e366cd233c7eadb7dbd1a42d58a0a6fb4745f015f3be883500ec27f1cbd0f91e4a7c99a3ae0c34482140477720262319b51d0e41574a885a07bdbc",
    ),
}

ACTORS = ("MellowParent.sys.mjs", "MellowChild.sys.mjs")
SCRIPTS = (
    "capture.js",
    "dialog.js",
    "download.js",
    "upload.js",
    "dropdown.js",
    "compositor.js",
    "surface.js",
    "order.js",
    "input.js",
    "accessibility.js",
    "protection.js",
    "policy.js",
    "document.js",
    "scheme.js",
    "tools.js",
    "profile.js",
    "forms.js",
    "host.js",
)
POLICIES = {
    "DisableAppUpdate": True,
    "DisableTelemetry": True,
    "DisableDefaultBrowserAgent": True,
    "DisableProfileImport": True,
    "DisableFirefoxAccounts": True,
    "DisableFirefoxStudies": True,
    "DisableFeedbackCommands": True,
    "DisablePocket": True,
    "DontCheckDefaultBrowser": True,
    "OfferToSaveLogins": False,
    "PasswordManagerEnabled": False,
    "PrintingEnabled": False,
}


def run(*command, cwd=OUT, **kwargs):
    subprocess.run(command, cwd=cwd, check=True, **kwargs)


def digest(path, algorithm="sha256"):
    with open(path, "rb") as source:
        return hashlib.file_digest(source, algorithm).hexdigest()


def verify(path, expected):
    if digest(path, "sha512" if len(expected) == 128 else "sha256") != expected:
        raise ValueError(f"Incorrect checksum for {path.name}")


def fetch(name):
    url, expected = FILES[name]
    dest = CACHE / name
    if not dest.exists():
        with tempfile.TemporaryDirectory(dir=CACHE) as folder:
            temp = Path(folder) / name
            cache = os.getenv("MELLOW_DOWNLOAD_CACHE")
            if cache and (Path(cache) / name).is_file():
                shutil.copyfile(Path(cache) / name, temp)
            else:
                run(
                    "curl",
                    "--fail",
                    "--show-error",
                    "--silent",
                    "--location",
                    "--retry",
                    "2",
                    "--proto",
                    "=https",
                    "--proto-redir",
                    "=https",
                    "--output",
                    temp,
                    url,
                )
            verify(temp, expected)
            temp.rename(dest)
    else:
        verify(dest, expected)
    return dest


def change(path, original, new):
    text = path.read_text()
    if text.count(original) != 1:
        raise ValueError(f"Unexpected source layout in {path.name}")
    path.write_text(text.replace(original, new))


def prepare_source():
    if SOURCE.exists():
        if (SOURCE / "sourcestamp.txt").read_text().splitlines()[0] != BUILD_ID:
            raise ValueError("The Gecko source tree has a different build ID.")
        return
    archive = fetch("source.tar.xz")
    with tempfile.TemporaryDirectory(dir=OUT) as folder:
        root = Path(folder)
        run(
            "tar", "-xf", archive, "--no-same-owner", "--strip-components=1", "-C", root
        )
        if (root / "sourcestamp.txt").read_text().splitlines()[0] != BUILD_ID:
            raise ValueError("The Gecko source archive has a different build ID.")
        # mach artifact install requires a VCS checkout, even with a local
        # input. Keep this identity strictly inside the ignored build tree.
        run("git", "init", "-q", "-b", "master", cwd=root)
        run("git", "add", "-f", "--", "sourcestamp.txt", cwd=root)
        run(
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
            "Record the upstream Gecko revision",
            "--",
            "sourcestamp.txt",
            cwd=root,
        )
        base = root / "browser/base"
        change(
            base / "jar.mn",
            "(content/browser-init.js)\n",
            "(content/browser-init.js)\n"
            + "".join(
                f"        content/browser/{name}     (content/{name})\n"
                for name in ("mellow-host.js", *ACTORS)
            ),
        )
        mark = "    this.delayedStartupFinished = true;\n"
        change(
            base / "content/browser-init.js",
            mark,
            mark + '    if (Services.env.exists("MELLOW_SURFACE")) {\n'
            '      Services.scriptloader.loadSubScript("chrome://browser/content/mellow-host.js", window);\n'
            "    }\n",
        )
        branding = root / "browser/branding/unofficial/configure.sh"
        change(branding, "MOZ_APP_DISPLAYNAME=Nightly", "MOZ_APP_DISPLAYNAME=Mellow")
        change(
            branding,
            "MOZ_MACBUNDLE_ID=nightlyunofficial",
            "MOZ_MACBUNDLE_ID=mellownexthelper",
        )
        root.rename(SOURCE)


def modules():
    body = "\n".join((HERE / name).read_text() for name in SCRIPTS)
    host = '(() => { "use strict";\n' + body + "\n})();\n"
    actors = {a: (HERE / a).read_bytes() for a in ACTORS}
    actors["MellowChild.sys.mjs"] += b"\n" + (REPO / "crates/surface/src/window-grip.js").read_bytes()
    compare = HERE.parents[1] / "crates/compare/src"
    actors["MellowChild.sys.mjs"] += b"\nconst mellowWords = %b;\n%b" % (
        (compare / "words.json").read_bytes(),
        (compare / "target.js").read_bytes(),
    )
    # Resolve DOM interfaces through the privileged actor's Xray wrappers.
    # Neither the scanner nor its callbacks are installed in page script.
    forms = REPO / "crates/forms/src/form.js"
    actors["MellowChild.sys.mjs"] += b"""
function createFormScanner(win, doc) {
  const { Document, Element, Node, HTMLInputElement } = win;
  %b
  return mellowForms(doc);
}
""" % forms.read_bytes()
    return {"mellow-host.js": host.encode(), **actors}


# GTK caches the window constraints before delayedStartupFinished. Waiting
# for our script to remove the browser's 500px minimum leaves narrow split
# panes with a buffer larger than their Wayland output.
WINDOW = '<html id="main-window"'
PANE_WINDOW = WINDOW + ' style="min-width:0!important;min-height:0!important"'
CONTENT = "chrome/browser/content/browser/"


def install_modules():
    window = SOURCE / "browser/base/content/browser.xhtml"
    if PANE_WINDOW not in window.read_text():
        change(window, WINDOW, PANE_WINDOW)
    for name, data in modules().items():
        path = SOURCE / "browser/base/content" / name
        path.write_bytes(data)
        run("node", "--check", path)


def mac_artifact():
    # Give mach an archive it can open without mounting the disk image or
    # bootstrapping libdmg-hfsplus. Keep both slices of the release binaries.
    original = fetch("firefox.dmg")
    archive = CACHE / f"firefox-macos-{VERSION}.tar"
    channel = CACHE / f"ChannelPrefs-{VERSION}"
    if not archive.exists() or not channel.exists():
        with tempfile.TemporaryDirectory(dir=CACHE) as folder:
            root = Path(folder)
            run(
                shutil.which("7zz") or "7z",
                "x",
                original,
                "Firefox/Firefox.app/*",
                cwd=root,
                stdout=subprocess.DEVNULL,
            )
            app = root / "Firefox/Firefox.app"
            contents = app / "Contents"
            version = (contents / "Resources/application.ini").read_text().splitlines()
            if f"BuildID={BUILD_ID}" not in version:
                raise ValueError("The Mac renderer has a different build ID.")
            # mach needs the separate ChannelPrefs input even with the
            # application updater disabled. The release image carries it.
            framework = contents / "Frameworks/ChannelPrefs.framework/ChannelPrefs"
            with tarfile.open(root / "mac.tar", "w") as tar:
                tar.add(app, arcname=app.name)
            framework.replace(channel)
            (root / "mac.tar").replace(archive)
    out = (
        OUT / "macos/dist/update_framework_artifacts/ChannelPrefs-localbuild.framework"
    )
    out.mkdir(parents=True, exist_ok=True)
    shutil.copy2(channel, out / "ChannelPrefs")
    return archive, None


def artifact(platform):
    if platform == "macos":
        return mac_artifact()
    if platform == "windows":
        original = fetch("setup-x64.exe")
        archive = CACHE / "firefox-win64.zip"
        native = CACHE / "win64"
        if not archive.exists():
            with tempfile.TemporaryDirectory(dir=CACHE) as folder:
                run(
                    "7z", "x", original, "core/*", cwd=folder, stdout=subprocess.DEVNULL
                )
                (Path(folder) / "core").rename(Path(folder) / "firefox")
                run(
                    "7z",
                    "a",
                    "-mx=1",
                    "win64.zip",
                    "firefox",
                    cwd=folder,
                    stdout=subprocess.DEVNULL,
                )
                if native.exists():
                    shutil.rmtree(native)
                (Path(folder) / "firefox").rename(native)
                (Path(folder) / "win64.zip").rename(archive)
        return archive, native
    archive = fetch("firefox.tar.xz")
    native = CACHE / "linux"
    if not native.exists():
        with tempfile.TemporaryDirectory(dir=CACHE) as folder:
            run(
                "tar",
                "-xf",
                archive,
                "--no-same-owner",
                "--strip-components=1",
                "-C",
                folder,
            )
            Path(folder).rename(native)
    return archive, native


def config(platform):
    options = {
        "linux": "",
        "windows": "ac_add_options --target=x86_64-pc-windows-msvc\n",
        "macos": "ac_add_options --disable-updater\n"
        + (
            "ac_add_options --target=aarch64-apple-darwin\n"
            if sys.platform != "darwin"
            else ""
        ),
    }
    path = OUT / f"{platform}.mozconfig"
    path.write_text(
        "ac_add_options --enable-application=browser\n"
        "ac_add_options --enable-artifact-builds\n"
        "ac_add_options --disable-tests\n"
        "ac_add_options --disable-bootstrap\n"
        "ac_add_options --with-branding=browser/branding/unofficial\n"
        "mk_add_options AUTOCLOBBER=1\n"
        f"mk_add_options MOZ_OBJDIR=@TOPSRCDIR@/../{platform}\n" + options[platform]
    )
    return path


def verify_stage(stage):
    app = (stage / "application.ini").read_text().splitlines()
    for entry in ("CodeName=Mellow", f"Version={VERSION}", f"BuildID={BUILD_ID}"):
        if entry not in app:
            raise ValueError(f"Unexpected Gecko application.ini, expected {entry}")
    with ZipFile(stage / "browser/omni.ja") as archive:
        for name, contents in modules().items():
            if archive.read(CONTENT + name) != contents:
                raise ValueError(f"Rebuild Gecko to update {name}")
        if (
            CONTENT + "browser.xhtml"
        ) not in archive.namelist() or PANE_WINDOW.encode() not in archive.read(
            CONTENT + "browser.xhtml"
        ):
            raise ValueError("Rebuild Gecko to support narrow panes.")
        for name, data in blocker().items():
            if archive.read("mellow-blocker/" + name) != data:
                raise ValueError(f"Rebuild Gecko to update {name}")
    if json.loads((stage / "distribution/policies.json").read_text()) != {
        "policies": POLICIES
    }:
        raise ValueError("The private renderer policies are missing.")


MAC_RUNTIME = "Helpers/Mellow Gecko.app/Contents"
MAC_HANDLERS = (
    "CFBundleDocumentTypes",
    "CFBundleURLTypes",
    "NSUserActivityTypes",
    "NSAppleScriptEnabled",
    "SMPrivilegedExecutables",
    "ASWebAuthenticationSessionWebBrowserSupportCapabilities",
)


def mac_helper_info(source):
    plist = plistlib.loads(source.read_bytes())
    if (
        plist.get("CFBundleExecutable") != "firefox"
        or plist.get("CFBundleIdentifier") != "org.mozilla.mellownexthelper"
    ):
        raise ValueError("Unexpected Mac renderer identity.")
    # Only the outer app may claim incoming links or register document
    # types. This nested app is launched directly by the Rust host.
    for key in MAC_HANDLERS:
        plist.pop(key, None)
    plist.update(
        LSUIElement=True,
        CFBundleIdentifier="app.mellownext.renderer.gecko",
        CFBundleName="Mellow Gecko",
    )
    return plistlib.dumps(plist)


def runtime_files(stage, names, prefix):
    stage = Path(stage).resolve(strict=True)
    files = {}
    for name in names:
        path = stage / name
        # The allowlist is fixed in the checkout, never read from a profile
        # or a generated bundle. Do not follow symlinks in packaged inputs.
        if (
            path.resolve() != path
            or not path.is_file()
            or path.stat().st_size == 0
            or ".." in Path(name).parts
            or Path(name).is_absolute()
        ):
            raise ValueError(f"Missing or invalid Gecko runtime file {name}")
        files[f"{prefix}/{name}"] = path
    return files


def package_files(platform, stage):
    if platform not in ("linux", "windows", "macos"):
        raise ValueError("Unknown Gecko platform.")
    mac = platform == "macos"
    prefix = MAC_RUNTIME if mac else "gecko"
    credits = "Resources/Credits" if mac else "credits"
    stage = Path(stage).resolve(strict=True)
    names = (HERE / f"{platform}.files").read_text().splitlines()
    files = runtime_files(stage, names, prefix)
    verify_stage(stage / "Resources" if mac else stage)
    files.update(support_files(credits))
    return files


def support_files(credits):
    support = (
        "NOTICE.txt",
        "build.py",
        "linux.files",
        "macos.files",
        "windows.files",
        "prefs.js",
        *SCRIPTS,
        *ACTORS,
    )
    return {f"{credits}/gecko/{name}": HERE / name for name in support}


def copy_package(platform, stage, destination):
    copy_files(package_files(platform, stage), destination)


def copy_files(files, destination):
    for name, path in files.items():
        target = destination / name
        target.parent.mkdir(exist_ok=True, parents=True)
        if target.exists() or target.is_symlink():
            raise ValueError(f"Duplicate package file {name}")
        if name == f"{MAC_RUNTIME}/Info.plist":
            target.write_bytes(mac_helper_info(path))
        else:
            shutil.copy2(path, target)


def build(platform, refresh):
    obj = OUT / platform
    installer = obj / "browser/installer"
    archive, native = artifact(platform)
    stage = obj / "dist/firefox"
    if platform == "macos":
        stage = stage / "Mellow.app/Contents/Resources"
    # A copied artifact tree may contain absolute symlinks to its builder.
    # Refresh the private archive directly, without invoking that tree's make.
    if refresh and (stage / "browser/omni.ja").is_file():
        stage_runtime(stage)
        return
    state = OUT / "build-state"
    state.mkdir(exist_ok=True)
    env = dict(
        os.environ,
        MOZBUILD_STATE_PATH=str(state),
        MOZCONFIG=str(config(platform)),
        MOZ_ARTIFACT_FILE=str(archive),
        MOZ_BUILD_DATE=BUILD_ID,
        MACH_NO_INTERACTIVE="1",
        DISABLE_TELEMETRY="1",
        MOZ_NOSPAM="1",
        MOZ_CRASHREPORTER_DISABLE="1",
        MOZBUILD_TELEMETRY="0",
        PYTHONDONTWRITEBYTECODE="1",
    )
    window = obj / "dist/bin/browser" / CONTENT / "browser.xhtml"
    if (
        not refresh
        or not (installer / "Makefile").exists()
        or not window.is_file()
        or PANE_WINDOW not in window.read_text()
    ):
        run("./mach", "--no-interactive", "configure", cwd=SOURCE, env=env)
        run("./mach", "--no-interactive", "build", "-j", "10", cwd=SOURCE, env=env)
    make = shutil.which("gmake") or "make"
    run(make, "-C", installer, "-s", "stage-package", cwd=SOURCE, env=env)
    stage = obj / "dist/firefox"
    if platform == "macos":
        stage = stage / "Mellow.app/Contents/Resources"
    else:
        for sig in native.rglob("*.sig"):
            path = sig.relative_to(native)
            if digest(stage / path.with_suffix("")) != digest(sig.with_suffix("")):
                raise ValueError(f"Upstream binary changed for {path}")
            shutil.copyfile(sig, stage / path)
    stage_runtime(stage)


@functools.cache
def blocker():
    build = runpy.run_path(str(HERE.parent / "blocker-extension/build.py"))
    return build["assets"]()


def package_modules(stage):
    additions = {CONTENT + name: data for name, data in modules().items()}
    additions.update({"mellow-blocker/" + k: v for k, v in blocker().items()})
    path = stage / "browser/omni.ja"
    with tempfile.TemporaryDirectory(dir=path.parent) as tmp:
        target = Path(tmp) / path.name
        with (
            ZipFile(path) as old,
            ZipFile(target, "w", ZIP_DEFLATED, compresslevel=1) as new,
        ):
            for name in old.namelist():
                if name not in additions and not name.startswith("mellow-blocker/"):
                    new.writestr(name, old.read(name))
            for name, data in additions.items():
                new.writestr(name, data)
        target.replace(path)


def stage_runtime(stage):
    policies = stage / "distribution/policies.json"
    policies.parent.mkdir(exist_ok=True)
    policies.write_text(json.dumps({"policies": POLICIES}, indent=2) + "\n")
    package_modules(stage)
    for obsolete in ["mellow-ubo.xpi", "uBlock-Origin-license.txt"]:
        (stage / obsolete).unlink(missing_ok=True)
    with ZipFile(stage / "omni.ja") as omni:
        (stage / "Gecko-license.html").write_bytes(
            omni.read("chrome/toolkit/content/global/license.html")
        )
    verify_stage(stage)
    print(stage)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("platform", choices=["linux", "windows", "macos"], nargs="+")
    cli.add_argument(
        "--refresh",
        action="store_true",
        help="repackage an existing build after JavaScript edits",
    )
    cli.add_argument(
        "--copy-linux",
        type=Path,
        help="copy only the verified renderer into a fresh Linux staging directory",
    )
    cli.add_argument(
        "--copy-macos",
        type=Path,
        help="copy the Mac renderer into a new Mellow Next.app/Contents directory",
    )
    opts = cli.parse_args()
    os.umask(0o077)
    if opts.copy_macos:
        if opts.platform != ["macos"] or opts.copy_linux:
            cli.error("--copy-macos expects only the macos target")
        stage = OUT / "macos/dist/firefox/Mellow.app/Contents"
        copy_package("macos", stage, opts.copy_macos)
        raise SystemExit(0)
    if opts.copy_linux:
        if opts.platform != ["linux"]:
            cli.error("--copy-linux expects only the linux target")
        copy_package("linux", OUT / "linux/dist/firefox", opts.copy_linux)
        raise SystemExit(0)
    CACHE.mkdir(parents=True, exist_ok=True)
    prepare_source()
    install_modules()
    for platform in opts.platform:
        build(platform, opts.refresh)
