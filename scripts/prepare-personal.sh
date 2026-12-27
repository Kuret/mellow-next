#!/usr/bin/env bash
# Add unpaired downloads to an existing private trial. A single rename
# publishes the four checked builds and their matching checksums.
set -euo pipefail
umask 077
if [[ $# != 4 ]]; then
    echo "Usage: prepare-personal.sh TRIAL_ROOT WINDOWS_ZIP ANDROID_APK LINUX_ARCHIVES" >&2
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

apksigner verify "$stage/Mellow-Next-Personal.apk"
aapt2 dump badging "$stage/Mellow-Next-Personal.apk" >"$stage/badging"
grep -q "^package: name='app.mellownext' " "$stage/badging"
rm "$stage/badging"
python3 - "$stage" "$root/target" <<'PY'
from pathlib import Path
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
        or item.startswith("/") or ".." in item.split("/")
        for item in names
    ):
        sys.exit("A personal package is missing files or contains unexpected files.")


def standalone(data):
    if trial in data:
        sys.exit("Choose a build without a trial address.")


with zipfile.ZipFile(folder / "Mellow-Next-Personal-Windows.zip") as package:
    check(set(package.namelist()), ["mellow-desktop.exe", "Demo.cmd", "cef/mellowcef.dll", "gecko/firefox.exe"])
    if "Mellow-Next.exe" in package.namelist() or package.testzip():
        sys.exit("Choose an intact personal Windows ZIP.")
    standalone(package.read("mellow-desktop.exe"))

with zipfile.ZipFile(folder / "Mellow-Next-Personal.apk") as package:
    apis = ["lib/" + abi + "/libmellow_session.so" for abi in ("arm64-v8a", "x86_64")]
    check(set(package.namelist()), apis)
    for api in apis:
        standalone(package.read(api))

for app in ("Mellow-Next", "Mellow-Next-Relay"):
    with tarfile.open(folder / (app + "-Linux-x64.tar.gz"), "r|gz") as package:
        names = set()
        for item in package:
            if item.isfile():
                names.add(item.name)
                if item.name == "Mellow-Next/mellow-desktop":
                    standalone(package.extractfile(item).read())
        required = ["mellow-relay", "mellow-rescue", "mellow-sync", "PERSONAL-SYNC.md"]
        if app == "Mellow-Next":
            required += ["Mellow-Next", "mellow-desktop", "cef/mellowcef", "gecko/firefox", "ublock.xpi"]
        check(names, [f"{app}/{name}" for name in required])
PY

(cd "$stage" && sha256sum Mellow-Next* > SHA256SUMS)
if [[ -d $target ]]; then
    # Never remove an unrelated directory. Only replace prior complete sets.
    (
        cd "$target"
        cmp <(printf '%s\n' *) <(cd "$stage" && printf '%s\n' *)
        [[ -z $(find . -mindepth 1 -maxdepth 1 \( ! -type f -o -name '.*' \) -print -quit) ]]
    )
    mv --exchange -T -- "$stage" "$target"
else
    mv -T --no-clobber -- "$stage" "$target"
    [[ ! -e $stage ]]
fi
echo "Personal builds ready in $target"
