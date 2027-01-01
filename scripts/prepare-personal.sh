#!/usr/bin/env bash
# Add unpaired downloads to an existing private trial. A single rename
# publishes the checked builds and their matching checksums.
set -euo pipefail
umask 077
checks=
if [[ ${1:-} == --android-checks ]]; then
    checks=${2:?Choose the Mellow Checks APK.}
    shift 2
fi
if [[ $# != 4 && $# != 5 ]]; then
    echo "Usage: prepare-personal.sh [--android-checks APK] TRIAL_ROOT WINDOWS_ZIP ANDROID_APK LINUX_ARCHIVES [APPLE_KITS]" >&2
    exit 2
fi
root=$1
[[ $root == /* ]] || root="$PWD/$root"
files="$root/files"
target="$files/personal"
for path in "$root" "$files"; do
    [[ -d $path && ! -L $path && -O $path && $(stat -c '%a' -- "$path") == 700 ]]
done
[[ -s $root/target && -f $files/Mellow-Next.apk && -f $files/Mellow-Next-Windows.zip ]]
[[ ! -L $target && ( ! -e $target || ( -d $target && -O $target ) ) ]]
stage=$(mktemp -d "$files/.personal.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
cp --reflink=auto -- "$2" "$stage/Mellow-Next-Personal-Windows.zip"
cp --reflink=auto -- "$3" "$stage/Mellow-Next-Personal.apk"
for name in Mellow-Next-Linux-x64.tar.gz Mellow-Next-Relay-Linux-x64.tar.gz; do
    cp --reflink=auto -- "$4/$name" "$stage/$name"
done

if [[ $# == 5 ]]; then
    for name in Mellow-Next-iOS.zip Mellow-Next-Apple-source.zip; do
        cp --reflink=auto -- "$5/$name" "$stage/$name"
    done
fi

apksigner verify "$stage/Mellow-Next-Personal.apk"
aapt2 dump badging "$stage/Mellow-Next-Personal.apk" >"$stage/badging"
grep -q "^package: name='app.mellownext' " "$stage/badging"
if [[ -n $checks ]]; then
    apk="$stage/Mellow-Next-Checks.apk"
    cp --reflink=auto -- "$checks" "$apk"
    apksigner verify "$apk"
    aapt2 dump badging "$apk" >"$stage/badging"
    grep -q "^package: name='app.mellownext.checks' " "$stage/badging"
    grep -q "^launchable-activity: name='app.mellownext.lab.SiteCheckActivity' " "$stage/badging"
    aapt2 dump xmltree "$apk" --file AndroidManifest.xml >"$stage/manifest"
    if grep -Eq 'android.permission.(RECORD_AUDIO|CAMERA)|app.mellownext.lab.(BrowserActivity|PreviewActivity)|android.intent.category.BROWSABLE|testOnly' "$stage/manifest"; then
        echo 'Choose the standalone Mellow Checks app.' >&2
        exit 1
    fi
    rm "$stage/manifest"
fi
rm "$stage/badging"
python3 - "$stage" "$root/target" "$(dirname "$0")/windows-zip.py" <<'PY'
from pathlib import Path
import io
import re
import runpy
import sys
import tarfile
import zipfile

folder = Path(sys.argv[1])
trial = Path(sys.argv[2]).read_bytes().strip()
if not trial:
    sys.exit("Missing trial address.")


def check(names, required):
    if not set(required) <= names or any(
        item.endswith((".sqlite", ".mellow.json", "setup-code.txt", "recovery-code.txt"))
        or item.lower().endswith("ladybird-driver.exe")
        or item.startswith("/") or ".." in item.split("/")
        for item in names
    ):
        sys.exit("A personal package is missing files or contains unexpected files.")


def standalone(data):
    if trial in data:
        sys.exit("Choose a build without a trial address.")


windows = runpy.run_path(sys.argv[3])
reject_distribution = windows["password_package"].reject_distribution
with zipfile.ZipFile(folder / "Mellow-Next-Personal-Windows.zip") as package:
    names = set(package.namelist())
    check(names, ["mellow-desktop.exe", "Demo.cmd", "cef/mellowcef.dll", "gecko/firefox.exe"])
    folded = {name.casefold() for name in names}
    if "mellow-next.exe" in folded or len(folded) != len(package.infolist()) or package.testzip():
        sys.exit("Choose an intact personal Windows ZIP.")
    desktop = package.read("mellow-desktop.exe")
    standalone(desktop)
    try:
        reject_distribution(names)
        windows["verify_chromium"](package, desktop)
        windows["verify_blocker"](package)
    except ValueError as error:
        sys.exit(str(error))
    standalone(package.read("cef/mellowcef.dll"))
    if "try-ladybird.cmd" in folded:
        sys.exit("Choose an intact personal Windows ZIP.")
    if "mellow-ladybird-browser.exe" in folded or any(n.startswith("ladybird/") for n in folded):
        check(names, ["mellow-ladybird-browser.exe", "ladybird/bin/ladybird.exe"])
        standalone(package.read("mellow-ladybird-browser.exe"))
        try:
            windows["verify_ladybird_archive"](package, desktop)
        except ValueError as error:
            sys.exit(str(error))
    windows["password_package"].personal_connector(folder, "windows", desktop)
    del desktop

for apk in folder.glob("*.apk"):
    with zipfile.ZipFile(apk) as package:
        apis = ["lib/" + abi + "/libmellow_session.so" for abi in ("arm64-v8a", "x86_64")]
        check(set(package.namelist()), apis)
        for api in apis:
            standalone(package.read(api))
        if apk.name != "Mellow-Next-Checks.apk":
            try:
                windows["verify_apk_blocker"](package)
            except ValueError as error:
                sys.exit(str(error))

linux = runpy.run_path(str(windows["ROOT"] / "scripts/release_linux.py"))
chromium = linux["Chromium"]()
for app in ("Mellow-Next", "Mellow-Next-Relay"):
    with tarfile.open(folder / (app + "-Linux-x64.tar.gz"), "r|gz") as package:
        names = set()
        for item in package:
            try:
                reject_distribution([item.name])
            except ValueError as error:
                sys.exit(str(error))
            if item.isfile():
                names.add(item.name)
                if item.name == linux["DESKTOP"]:
                    desktop = package.extractfile(item).read()
                    standalone(desktop)
                    chromium.read(item.name, io.BytesIO(desktop))
                    windows["password_package"].personal_connector(folder, "linux", desktop)
                elif app == "Mellow-Next":
                    chromium.read(item.name, package.extractfile(item))
        required = ["mellow-relay", "mellow-rescue", "mellow-sync", "PERSONAL-SYNC.md"]
        if app == "Mellow-Next":
            required += ["Mellow-Next", "mellow-desktop", "gecko/firefox"]
        check(names, [f"{app}/{name}" for name in required])
try:
    chromium.check()
except ValueError as error:
    sys.exit(str(error))

apple = folder / "Mellow-Next-iOS.zip"
if apple.exists():
    with zipfile.ZipFile(apple) as kit:
        root = "Mellow-Next-iOS/"
        check(set(kit.namelist()), [root + name for name in (
            "Core/MellowCore.swift", "Core/module.modulemap", "Core/MellowCoreFFI.h",
            "Core/iphoneos/libmellow_session.a", "Core/iphonesimulator/libmellow_session.a",
            "MellowNext.xcodeproj/project.pbxproj", "MellowNext/Info.plist", "REVISION",
        )])
        revision = kit.read(root + "REVISION").strip()
        if not re.fullmatch(b"[a-f0-9]{40,64}", revision):
            sys.exit("The iOS kit has no valid source revision.")
        if b"PBXShellScriptBuildPhase" in kit.read(root + "MellowNext.xcodeproj/project.pbxproj"):
            sys.exit("Choose the Xcode-only kit.")
        for item in kit.namelist():
            standalone(kit.read(item))
    with zipfile.ZipFile(folder / "Mellow-Next-Apple-source.zip") as source:
        check(set(source.namelist()), ["Mellow-Next/" + name for name in (
            "scripts/macos-app.sh", "scripts/ios-core.sh", "docs/APPLE.md", "Cargo.lock",
        )])
        if source.comment != revision:
            sys.exit("The Apple source and iOS kit are from different builds.")
        for item in source.namelist():
            standalone(source.read(item))

# Allow adding a checks app or both Apple kits. Never replace unrelated
# files or silently remove a kit that is already available.
previous = folder.parent / "personal"
if previous.is_dir():
    current = {p.name for p in previous.iterdir()}
    planned = {p.name for p in folder.iterdir()} | {"SHA256SUMS"}
    apple_kits = {"Mellow-Next-iOS.zip", "Mellow-Next-Apple-source.zip"}
    checks = {"Mellow-Next-Checks.apk"}
    connectors = set(windows["password_package"].CONNECTORS.values())
    if not any(current == planned - a - c - p
               for a in (set(), apple_kits) for c in (set(), checks) for p in (set(), connectors)):
        sys.exit("The existing download folder contains a different set of files.")
PY

(cd "$stage" && sha256sum Mellow-Next* > SHA256SUMS)
if [[ -d $target ]]; then
    # Never remove an unrelated directory. Only replace prior complete sets.
    (
        cd "$target"
        [[ -z $(find . -mindepth 1 -maxdepth 1 \( ! -type f -o -name '.*' \) -print -quit) ]]
    )
    mv --exchange -T -- "$stage" "$target"
else
    mv -T --no-clobber -- "$stage" "$target"
    [[ ! -e $stage ]]
fi
echo "Personal builds ready in $target"
