#!/usr/bin/env bash
# Called only by test-updates.py with the signed, downloaded lab. The
# browser itself never opens a saved Ladybird profile in this archive.
set -euo pipefail
umask 077
ulimit -c 0
archive=$(realpath -e "$1")
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
tar --zstd --no-same-owner --no-same-permissions -C "$work" -xf "$archive"
kit="$work/Mellow-Ladybird"
(cd "$kit"; sha256sum --quiet --check SHA256SUMS)
pins=helpers/ladybird/pins.json
cmp "$kit/credits/pins.json" "$pins"

# RPATH changes during packaging. The original build IDs stay intact.
build_id() {
    local id
    id=$(LC_ALL=C readelf -n "$1" | awk '/Build ID: / {print $3}')
    [[ $id =~ ^[0-9a-f]{16,128}$ ]] || return 1
    printf '%s\n' "$id"
}

prior="$PWD/target/ladybird/$(jq -er '.previous.revision' "$pins")"
snapshot="$PWD/target/ladybird/$(jq -er '.snapshot.revision' "$pins")"
build="$prior/src/Build/release"
next="$snapshot/src/Build/release"
library=lib/liblagom-web.so.0
old_id=$(build_id "$build/$library")
new_id=$(build_id "$kit/runtime/ladybird/$library")
[[ $old_id != "$new_id" ]]
for file in "$library" bin/mellow-ladybird libexec/ladybird-render; do
    expected=$(build_id "$next/$file")
    actual=$(build_id "$kit/runtime/ladybird/$file")
    [[ $actual == "$expected" ]]
done
printf 'LibWeb %s -> %s\n' "$old_id" "$new_id"
before="$prior/ublock-1.78.0.xpi"
after="$kit/runtime/ublock.xpi"
printf '%s  %s\n' "$(jq -er '.prior_ublock.sha256' "$pins")" "$before" \
    "$(jq -er '.ublock.sha256' "$pins")" "$after" | sha256sum --check --quiet

mkdir "$work/profile"
cargo test --locked -p mellow-host --features ladybird-profiles --test web --no-run --message-format=json >"$work/build.json"
testbin=$(jq -er 'select(.target.name=="web" and .executable)|.executable' "$work/build.json")
test -x "$testbin"
trial() {
    local stage=$1 helper=$2 xpi=$3 version=$4
    shift 4
    timeout -k 2s 90s bwrap --die-with-parent --new-session --unshare-all --clearenv \
        --setenv PATH /usr/bin --setenv LANG C.UTF-8 --setenv HOME /tmp --setenv XDG_RUNTIME_DIR /tmp --setenv TMPDIR /tmp \
        --setenv MELLOW_LADYBIRD "$helper" --setenv MELLOW_EXTENSION_UPGRADE "$stage" \
        --ro-bind /usr /usr --ro-bind /bin /bin --ro-bind /lib /lib --ro-bind-try /lib64 /lib64 \
        --ro-bind "$PWD/helpers/ladybird/fonts.conf" /etc/fonts/fonts.conf --ro-bind-try /etc/ld.so.cache /etc/ld.so.cache \
        --ro-bind /etc/hosts /etc/hosts --ro-bind-try /etc/nsswitch.conf /etc/nsswitch.conf \
        --proc /proc --dev /dev --tmpfs /tmp --tmpfs /run --tmpfs /dev/shm \
        --ro-bind "$testbin" /test --ro-bind "$xpi" /mellow-fixture/ublock.xpi \
        --bind "$work/profile" /tmp/extension-upgrade "$@" --chdir /tmp -- \
        /test --ignored --nocapture --exact ladybird_profiles::ladybird_extension_upgrade 2>&1 | tee "$work/$stage.log"
    grep -Fq 'test result: ok. 1 passed' "$work/$stage.log"
    grep -Fq "uBlock0@raymondhill.net $version (MV2)" "$work/$stage.log"
}
mounts=()
for sub in bin lib libexec share vcpkg_installed/x64-linux-dynamic/lib; do
    mounts+=(--ro-bind "$build/$sub" "$build/$sub")
done
trial prior "$build/bin/mellow-ladybird-prior" "$before" 1.78.0 "${mounts[@]}"
trial current /ladybird/bin/mellow-ladybird "$after" 1.78.2 --ro-bind "$kit/runtime/ladybird" /ladybird

# The separate UI trial must also run from the verified kit, including
# its patched runner and sandbox, without any build tree paths.
python3 -B scripts/ladybird-site-smoke.py --kit "$kit"
